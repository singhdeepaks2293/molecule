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
} from "../components/primitives";
import { EmptyState, ErrorState, LoadingState } from "../components/feedback";
import { DataTable, type Column } from "../components/Table";
import { getApi, hasPermission, isDesignPreview } from "../lib/api";
import { useToast } from "../lib/toast";
import {
  CHECK_CAPABILITIES,
  CHECK_PLATFORMS,
  CHECK_SEVERITIES,
  CHECK_TEST_TYPES,
  COMPARISON_OPERATORS,
  PERM_CHECKS_MANAGE,
  PERM_CHECKS_PUBLISH,
  blankCheckSpec,
  blankDraft,
  blankParameter,
  blockingTestFailures,
  checkResultTone,
  checkSpecErrors,
  checkStatusLabel,
  draftFromVersion,
  isRowTest,
  packNeedsTestBeforePublish,
  packVersionToYaml,
  parseModeOf,
  parsePackYaml,
  renderValue,
  severityLabel,
  templateFieldList,
  templateNameOfParse,
  unevaluatedReasonLabel,
  verdictLabel,
  type PackDraft,
} from "../lib/step17";
import type {
  CheckPackTestResult,
  CheckParameter,
  CheckSpec,
  TextFsmTemplate,
} from "../../shared/ipc";

/**
 * Check pack editor (ITSM Step 17, design §8) — dual editor.
 *
 * One pack, two doors. A FORM for the common case (pick the
 * capability from a dropdown, pick the parse mode raw vs
 * textfsm per check, pick the field / comparison, type the
 * expected value, set the severity; parameters declared once
 * and referenced with `{{ }}`) and a YAML tab (paste / edit /
 * export the pack YAML). Both save to the same versioned
 * object, so a pack written in the form and a pack written in
 * YAML are the same thing underneath.
 *
 * Test-before-publish (§8.3): pick a lab CI, fill sample
 * parameters, run the pack read-only through the Relay. The
 * result shows each check with expected vs observed, live. A
 * failing test blocks publish for `block` / `halt` checks —
 * the publish button says why. Publish is in-app versioned
 * records, NOT a Git file: there is no commit / merge-request
 * activation step (that is VireoNet's flow, deliberately not
 * copied).
 *
 * What this page shows, honestly:
 * - Everything comes from the engine (`checks.pack.*`). Until
 *   the engine implements those methods, every call returns the
 *   engine's honest refusal and the page shows that error —
 *   never invented packs or test results.
 * - The form offers only capabilities, fields and commands
 *   that exist for that platform. The capability list prefers
 *   the engine's allow-list (`relay.platform.listCapabilities`)
 *   and falls back to the static Step 17 list when the engine
 *   does not answer it.
 * - `row` / `no_row` expectations require `parse: textfsm`
 *   (shown as an inline error, never silently accepted).
 * - Row keys auto-fill from the resolved template's Value
 *   fields (`textfsm.template.validate` on the template body),
 *   with the template name and version shown; when the engine
 *   cannot provide the field list, the keys are typed manually
 *   and the page says so.
 */

function whereToText(where: Record<string, string> | undefined): string {
  if (!where) return "";
  return Object.entries(where)
    .map(([k, v]) => `${k}: ${v}`)
    .join("\n");
}

function textToWhere(text: string): Record<string, string> | undefined {
  const out: Record<string, string> = {};
  for (const line of text.split("\n")) {
    const trimmed = line.trim();
    if (!trimmed) continue;
    const colon = trimmed.indexOf(":");
    if (colon < 0) {
      out[trimmed] = "";
    } else {
      out[trimmed.slice(0, colon).trim()] = trimmed.slice(colon + 1).trim();
    }
  }
  return Object.keys(out).length > 0 ? out : undefined;
}

function expectToText(value: unknown): string {
  if (value === undefined || value === null) return "";
  if (typeof value === "string") return value;
  try {
    return JSON.stringify(value);
  } catch {
    return String(value);
  }
}

function textToExpect(text: string): unknown {
  const trimmed = text.trim();
  if (trimmed === "") return undefined;
  try {
    return JSON.parse(trimmed);
  } catch {
    return trimmed;
  }
}

function CheckCard({
  spec,
  phase,
  parameters,
  capabilities,
  templates,
  onChange,
  onRemove,
  onResolveTemplateFields,
  templateFields,
  templateSource,
}: {
  spec: CheckSpec;
  phase: "pre" | "post";
  parameters: CheckParameter[];
  capabilities: string[];
  templates: TextFsmTemplate[];
  onChange: (next: CheckSpec) => void;
  onRemove: () => void;
  onResolveTemplateFields: (templateName: string) => void;
  templateFields: string[];
  templateSource: string;
}) {
  const errors = checkSpecErrors(spec, parameters, phase);
  const parseMode = parseModeOf(spec.parse);
  const templateName = templateNameOfParse(spec.parse);
  const rowTest = isRowTest(spec.test);
  const set = (patch: Partial<CheckSpec>) => onChange({ ...spec, ...patch });
  const row = spec.row ?? {};

  return (
    <Card title={spec.name ? `Check — ${spec.name}` : "New check"}>
      <div style={{ display: "flex", gap: 12, flexWrap: "wrap" }}>
        <div style={{ minWidth: 220, flex: "1 1 220px" }}>
          <TextField
            id={`check-name-${phase}-${spec.name}`}
            label="Check name"
            hint="Lowercase, 2–64 chars ([a-z][a-z0-9_])."
            value={spec.name}
            onChange={(e) => set({ name: e.target.value })}
            autoComplete="off"
            required
          />
        </div>
        <div style={{ minWidth: 220, flex: "1 1 220px" }}>
          <TextField
            id={`check-desc-${phase}-${spec.name}`}
            label="Description (optional)"
            value={spec.description ?? ""}
            onChange={(e) => set({ description: e.target.value })}
            autoComplete="off"
          />
        </div>
        <div style={{ minWidth: 220, flex: "1 1 220px" }}>
          <Select
            id={`check-collect-${phase}-${spec.name}`}
            label="Collect (capability)"
            hint="A capability, never a raw command string."
            value={spec.collect}
            options={[...capabilities]}
            onChange={(e) => set({ collect: e.target.value })}
            required
          />
        </div>
        <div style={{ minWidth: 220, flex: "1 1 220px" }}>
          <Select
            id={`check-parse-${phase}-${spec.name}`}
            label="Parse mode"
            hint="raw is the default; textfsm:<name> is opt-in."
            value={parseMode === "textfsm" ? `textfsm:${templateName}` : "raw"}
            options={[
              { value: "raw", label: "raw — judge the raw output" },
              ...templates.map((t) => ({
                value: `textfsm:${t.name}`,
                label: `textfsm:${t.name} — ${t.command} (${t.scope}, v${t.currentVersion})`,
              })),
            ]}
            onChange={(e) => {
              const v = e.target.value;
              if (v === "raw") {
                set({ parse: "raw" });
              } else {
                set({ parse: v });
                onResolveTemplateFields(v.slice("textfsm:".length));
              }
            }}
          />
        </div>
        <div style={{ minWidth: 200, flex: "1 1 200px" }}>
          <Select
            id={`check-test-${phase}-${spec.name}`}
            label="Test"
            value={spec.test ?? "assertion"}
            options={[...CHECK_TEST_TYPES]}
            onChange={(e) => set({ test: e.target.value })}
          />
        </div>
        <div style={{ minWidth: 200, flex: "1 1 200px" }}>
          <Select
            id={`check-severity-${phase}-${spec.name}`}
            label="On fail (severity)"
            hint="Severity is never implicit."
            value={spec.on_fail}
            options={CHECK_SEVERITIES.map((s) => ({ value: s, label: severityLabel(s) }))}
            onChange={(e) => set({ on_fail: e.target.value as CheckSpec["on_fail"] })}
            required
          />
        </div>
        <div style={{ minWidth: 200, flex: "1 1 200px" }}>
          <Select
            id={`check-onmissing-${phase}-${spec.name}`}
            label="On missing (unevaluated)"
            hint="Default: follows the severity. skip is informational only."
            value={spec.on_missing ?? ""}
            placeholder="Follow severity"
            options={[
              { value: "skip", label: "skip — treat as skipped" },
              { value: "fail", label: "fail — treat as failed" },
            ]}
            onChange={(e) => set({ on_missing: e.target.value ? (e.target.value as "skip" | "fail") : undefined })}
          />
        </div>
        {phase === "post" ? (
          <div style={{ minWidth: 220, flex: "1 1 220px" }}>
            <Select
              id={`check-dimension-${phase}-${spec.name}`}
              label="Verification dimension"
              hint="Configuration = intended config landed. Operational = network state is healthy. A dimension with no mandatory checks is not applicable."
              value={spec.dimension ?? ""}
              placeholder="Engine classification"
              options={[
                { value: "configuration", label: "Configuration" },
                { value: "operational", label: "Operational" },
              ]}
              onChange={(e) => set({ dimension: e.target.value ? (e.target.value as "configuration" | "operational") : undefined })}
            />
          </div>
        ) : null}
      </div>

      {parseMode === "textfsm" && templateName ? (
        <p className="form-note" style={{ marginTop: 8 }}>
          Parsing with template <code>{templateName}</code>
          {templateSource ? ` — ${templateSource}` : " — the engine has not reported which template version resolves yet."}
        </p>
      ) : null}

      {rowTest ? (
        <div style={{ marginTop: 12 }}>
          <h4 style={{ margin: "0 0 8px" }}>Row keys</h4>
          {parseMode !== "textfsm" ? (
            <p className="form-error">
              Test “{spec.test}” needs parsed rows, so it requires parse: textfsm — pick a template above or switch to the “assertion” test.
            </p>
          ) : templateFields.length === 0 ? (
            <p className="form-note">
              The template’s Value field list is not available from the engine yet — type the row keys manually below (one per line, <code>field: expected value</code>).
            </p>
          ) : (
            <p className="form-note">
              Row keys auto-filled from template <code>{templateName}</code>
              {templateSource ? ` (${templateSource})` : ""}: {templateFields.join(", ")}. Fill in the expected value for each key you want to assert on.
            </p>
          )}
          {(templateFields.length > 0 ? templateFields : Object.keys(row)).map((field) => (
            <div key={field} style={{ display: "flex", gap: 12, marginBottom: 8, alignItems: "flex-end" }}>
              <div style={{ minWidth: 160 }}>
                <TextField
                  id={`check-row-key-${phase}-${spec.name}-${field}`}
                  label="Row key"
                  value={field}
                  onChange={() => undefined}
                  disabled
                  autoComplete="off"
                />
              </div>
              <div style={{ flex: "1 1 200px" }}>
                <TextField
                  id={`check-row-value-${phase}-${spec.name}-${field}`}
                  label="Expected value"
                  hint="May reference a parameter with {{ name }}."
                  value={expectToText(row[field])}
                  onChange={(e) =>
                    set({ row: { ...row, [field]: textToExpect(e.target.value) } })
                  }
                  autoComplete="off"
                />
              </div>
            </div>
          ))}
          <p>
            <Button
              variant="ghost"
              onClick={() => {
                const next = { ...row, "": "" };
                set({ row: next });
              }}
            >
              Add row key
            </Button>
          </p>
        </div>
      ) : null}

      <div style={{ marginTop: 12 }}>
        <TextField
          id={`check-field-${phase}-${spec.name}`}
          label="Field (optional)"
          hint="Dotted field path for field_range / all_rows, e.g. bgp.neighbors[65002].state."
          value={spec.field ?? ""}
          onChange={(e) => set({ field: e.target.value || undefined })}
          autoComplete="off"
        />
      </div>
      <div style={{ marginTop: 12 }}>
        <Textarea
          id={`check-where-${phase}-${spec.name}`}
          label="Where filter (optional)"
          hint="One field: regex per line, e.g. vlan_id: {{ vlan_id }}. Templated with the change parameters."
          rows={2}
          value={whereToText(spec.where)}
          onChange={(e) => set({ where: textToWhere(e.target.value) })}
        />
      </div>
      <div style={{ marginTop: 12, display: "flex", gap: 12, flexWrap: "wrap" }}>
        <div style={{ minWidth: 200, flex: "1 1 200px" }}>
          <Select
            id={`check-op-${phase}-${spec.name}`}
            label="Comparison (optional)"
            value={spec.op ?? ""}
            placeholder="No comparison"
            options={[...COMPARISON_OPERATORS]}
            onChange={(e) => set({ op: e.target.value || undefined })}
          />
        </div>
        <div style={{ minWidth: 220, flex: "1 1 220px" }}>
          <TextField
            id={`check-expect-${phase}-${spec.name}`}
            label="Expected value"
            hint="May reference a parameter with {{ name }}. JSON is parsed, otherwise text."
            value={expectToText(spec.expect ?? spec.value)}
            onChange={(e) => set({ expect: textToExpect(e.target.value), value: undefined })}
            autoComplete="off"
          />
        </div>
      </div>
      <div style={{ marginTop: 12 }}>
        <Textarea
          id={`check-assert-${phase}-${spec.name}`}
          label="Assertion (free text, optional)"
          hint='Fact assertion or output matcher, e.g. record[username == "{{ username }}"].type == 9 or: no line matches "password 0 ".'
          rows={2}
          value={spec.assert ?? ""}
          onChange={(e) => set({ assert: e.target.value || undefined })}
        />
      </div>

      {errors.length > 0 ? (
        <ul style={{ marginTop: 12 }} role="alert" aria-label="Check errors">
          {errors.map((err) => (
            <li key={err} className="form-error">
              {err}
            </li>
          ))}
        </ul>
      ) : null}

      <p style={{ marginTop: 12 }}>
        <Button variant="danger" onClick={onRemove}>
          Remove check
        </Button>
      </p>
    </Card>
  );
}

const TEST_RESULT_COLUMNS: Column<{ checkName: string; status: string; reason?: string | null; expected?: unknown; observed?: unknown; evidenceIds?: string[] }>[] = [
  {
    key: "checkName",
    header: "Check",
    render: (r) => <code>{r.checkName}</code>,
    sortable: true,
    sortValue: (r) => r.checkName,
  },
  {
    key: "status",
    header: "Status",
    render: (r) => <Badge tone={checkResultTone(r.status)}>{checkStatusLabel(r.status)}</Badge>,
    sortable: true,
    sortValue: (r) => r.status,
  },
  {
    key: "expected",
    header: "Expected",
    render: (r) => <code>{renderValue(r.expected)}</code>,
  },
  {
    key: "observed",
    header: "Observed",
    render: (r) => <code>{renderValue(r.observed)}</code>,
  },
  {
    key: "reason",
    header: "Reason",
    render: (r) =>
      r.status === "unevaluated" ? unevaluatedReasonLabel(r.reason) : r.reason ?? "—",
  },
  {
    key: "evidence",
    header: "Evidence",
    render: (r) =>
      r.evidenceIds && r.evidenceIds.length > 0 ? r.evidenceIds.map((id) => <code key={id}>{id}</code>) : "—",
  },
];

export function CheckPackEditor({
  packId,
  version,
  onClose,
  onSaved,
}: {
  packId?: string;
  version?: number;
  onClose: () => void;
  onSaved: () => void;
}) {
  const { notify } = useToast();
  const canManage = isDesignPreview || hasPermission(PERM_CHECKS_MANAGE);
  const canPublish = isDesignPreview || hasPermission(PERM_CHECKS_PUBLISH);

  const [draft, setDraft] = useState<PackDraft>(blankDraft());
  const [currentVersion, setCurrentVersion] = useState<number | undefined>(version);
  const [loading, setLoading] = useState(Boolean(packId));
  const [loadError, setLoadError] = useState<string | null>(null);
  const [tab, setTab] = useState("form");
  const [yamlText, setYamlText] = useState("");
  const [yamlError, setYamlError] = useState<string | null>(null);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [saveBusy, setSaveBusy] = useState(false);
  const [capabilities, setCapabilities] = useState<string[]>([...CHECK_CAPABILITIES]);
  const [templates, setTemplates] = useState<TextFsmTemplate[]>([]);
  const [templatesError, setTemplatesError] = useState<string | null>(null);
  const [templateFields, setTemplateFields] = useState<Record<string, string[]>>({});
  const [templateSource, setTemplateSource] = useState<Record<string, string>>({});
  const [testTargetCiId, setTestTargetCiId] = useState("");
  const [testParamValues, setTestParamValues] = useState<Record<string, string>>({});
  const [testResult, setTestResult] = useState<CheckPackTestResult | null>(null);
  const [testError, setTestError] = useState<string | null>(null);
  const [testBusy, setTestBusy] = useState(false);
  const [publishBusy, setPublishBusy] = useState(false);
  const [publishError, setPublishError] = useState<string | null>(null);

  const isNew = !packId;

  const loadPack = useCallback(async () => {
    if (!packId) return;
    setLoading(true);
    const res = await getApi().getCheckPack(packId, version);
    setLoading(false);
    if (!res.ok) {
      setLoadError(res.error.message);
      return;
    }
    const pack = res.data;
    const ver =
      pack.current ??
      (pack.versions ?? []).find((v) => v.version === (version ?? pack.currentVersion));
    if (!ver) {
      setLoadError(
        `The engine returned pack ${pack.id} without version ${version ?? pack.currentVersion} — the editor cannot start from the real version.`,
      );
      return;
    }
    setDraft(draftFromVersion(ver, pack.name, pack.changeType, pack.platform));
    setCurrentVersion(ver.version);
    setLoadError(null);
  }, [packId, version]);

  useEffect(() => {
    void loadPack();
  }, [loadPack]);

  const loadCapabilitiesAndTemplates = useCallback(async () => {
    const api = getApi();
    const caps = await api.listRelayCapabilities(draft.platform);
    if (caps.ok && caps.data.length > 0) {
      const supported = caps.data.filter((c) => c.supported).map((c) => c.capability);
      if (supported.length > 0) setCapabilities(supported);
    }
    const tpl = await api.listTextFsmTemplates({ platform: draft.platform });
    if (tpl.ok) {
      setTemplates(tpl.data);
      setTemplatesError(null);
    } else {
      setTemplates([]);
      setTemplatesError(tpl.error.message);
    }
  }, [draft.platform]);

  useEffect(() => {
    void loadCapabilitiesAndTemplates();
  }, [loadCapabilitiesAndTemplates]);

  const draftVersion = useMemo(
    () => ({
      id: packId ?? "draft",
      packId: packId ?? "draft",
      version: currentVersion ?? 1,
      parameters: draft.parameters,
      pre: draft.pre,
      post: draft.post,
      status: "draft" as const,
    }),
    [packId, currentVersion, draft],
  );

  const formErrors = useMemo(() => {
    const errors: string[] = [];
    if (!draft.name.trim()) errors.push("The pack needs a name.");
    if (!draft.changeType.trim()) errors.push("The pack needs a change type.");
    if (!draft.platform.trim()) errors.push("The pack needs a platform.");
    for (const [phase, specs] of [["pre", draft.pre], ["post", draft.post]] as const) {
      for (const spec of specs) {
      for (const err of checkSpecErrors(spec, draft.parameters, phase)) {
        errors.push(`${spec.name || "(unnamed check)"}: ${err}`);
      }
      }
    }
    return errors;
  }, [draft]);

  const blocking = testResult ? blockingTestFailures(draftVersion, testResult.results) : [];
  const needsTest = packNeedsTestBeforePublish(draftVersion);
  const publishBlockedReason = !canPublish
    ? "Publishing needs checks:publish (Admin only)."
    : formErrors.length > 0
      ? "Fix the authoring errors above before publishing."
      : needsTest && !testResult
        ? "This pack has block / halt checks — run a test against a lab CI before publishing (design §8.3)."
        : blocking.length > 0
          ? `The last test failed on blocking check(s): ${blocking.join(", ")} — fix the pack and re-test before publishing.`
          : null;

  const resolveTemplateFields = useCallback(
    async (templateName: string) => {
      if (templateFields[templateName]) return;
      const found = templates.find((t) => t.name === templateName);
      if (!found) return;
      const res = await getApi().getTextFsmTemplate(found.id);
      if (!res.ok) return;
      const tpl = res.data;
      const body = tpl.body ?? tpl.current?.body ?? "";
      const fields = templateFieldList(tpl, null);
      if (fields.length > 0) {
        setTemplateFields((prev) => ({ ...prev, [templateName]: fields }));
        setTemplateSource((prev) => ({
          ...prev,
          [templateName]: `template ${tpl.name} v${tpl.currentVersion} (${tpl.scope})`,
        }));
        return;
      }
      if (body) {
        const validated = await getApi().validateTextFsmTemplate({ body, platform: tpl.platform, command: tpl.command });
        if (validated.ok && validated.data.values.length > 0) {
          setTemplateFields((prev) => ({ ...prev, [templateName]: validated.data.values }));
          setTemplateSource((prev) => ({
            ...prev,
            [templateName]: `template ${tpl.name} v${tpl.currentVersion} (${tpl.scope}) — Value fields from validate`,
          }));
        }
      }
    },
    [templates, templateFields],
  );

  const switchTab = (next: string) => {
    if (next === "yaml") {
      setYamlText(packVersionToYaml(draft, currentVersion));
      setYamlError(null);
      setTab("yaml");
      return;
    }
    // YAML -> form: parse, and refuse to leave the YAML tab on error.
    try {
      const parsed = parsePackYaml(yamlText);
      setDraft(parsed);
      setYamlError(null);
      setTab("form");
    } catch (err) {
      setYamlError(err instanceof Error ? err.message : String(err));
    }
  };

  const saveDraft = async () => {
    if (formErrors.length > 0) {
      setSaveError("Fix the authoring errors above before saving.");
      return;
    }
    setSaveError(null);
    setSaveBusy(true);
    const api = getApi();
    const payload = {
      parameters: draft.parameters,
      pre: draft.pre,
      post: draft.post,
      sourceYaml: packVersionToYaml(draft, currentVersion),
    };
    const res = isNew
      ? await api.createCheckPack({
          name: draft.name.trim(),
          changeType: draft.changeType.trim(),
          platform: draft.platform,
          ...payload,
        })
      : await api.updateCheckPack({ packId: packId as string, version: currentVersion ?? 1, ...payload });
    setSaveBusy(false);
    if (!res.ok) {
      notify("error", res.error.message);
      setSaveError(res.error.message);
      return;
    }
    notify("success", isNew ? `Check pack ${res.data.name} created as a draft.` : `Draft version ${res.data.currentVersion} saved.`);
    setCurrentVersion(res.data.currentVersion);
    onSaved();
  };

  const runTest = async () => {
    if (!packId) {
      setTestError("Save the draft first — a test runs against a stored pack version.");
      return;
    }
    if (!testTargetCiId.trim()) {
      setTestError("A lab CI id is required for the test run.");
      return;
    }
    setTestError(null);
    setTestResult(null);
    setTestBusy(true);
    const parameters: Record<string, unknown> = {};
    for (const p of draft.parameters) {
      const raw = testParamValues[p.name];
      if (raw === undefined || raw === "") continue;
      parameters[p.name] = p.type === "number" ? Number(raw) : p.type === "boolean" ? raw === "true" : raw;
    }
    const res = await getApi().testCheckPack({
      packId,
      version: currentVersion ?? 1,
      targetCiId: testTargetCiId.trim(),
      parameters,
    });
    setTestBusy(false);
    if (!res.ok) {
      notify("error", res.error.message);
      setTestError(res.error.message);
      return;
    }
    setTestResult(res.data);
  };

  const publish = async () => {
    if (!packId || publishBlockedReason) return;
    setPublishError(null);
    setPublishBusy(true);
    const res = await getApi().publishCheckPack({ packId, version: currentVersion ?? 1 });
    setPublishBusy(false);
    if (!res.ok) {
      notify("error", res.error.message);
      setPublishError(res.error.message);
      return;
    }
    notify("success", `Check pack ${res.data.name} published as version ${res.data.currentVersion}. The version is now frozen.`);
    onSaved();
  };

  const exportYaml = () => {
    const blob = new Blob([yamlText || packVersionToYaml(draft, currentVersion)], { type: "text/yaml" });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = `${draft.name || "check-pack"}.yaml`;
    a.click();
    URL.revokeObjectURL(url);
  };

  if (!canManage) {
    return (
      <>
        <PageHeader drawingNo="MOL-CE-001" title={isNew ? "New check pack" : "Edit check pack"} />
        <EmptyState
          title="No check authoring permission"
          description="Authoring check pack drafts needs checks:manage (Admin or Operator). Reading packs needs checks:read — the pack list is still readable from the Checks page."
        />
        <p style={{ marginTop: 12 }}>
          <Button variant="ghost" onClick={onClose}>
            Back to Checks
          </Button>
        </p>
      </>
    );
  }

  if (loading) return <LoadingState label="Loading check pack…" />;
  if (loadError) {
    return (
      <>
        <PageHeader drawingNo="MOL-CE-001" title="Edit check pack" />
        <ErrorState title="Could not load check pack" description={loadError} onRetry={() => void loadPack()} />
        <p style={{ marginTop: 12 }}>
          <Button variant="ghost" onClick={onClose}>
            Back to Checks
          </Button>
        </p>
      </>
    );
  }

  const updateSpec = (phase: "pre" | "post", index: number, next: CheckSpec) => {
    setDraft((prev) => ({
      ...prev,
      [phase]: prev[phase].map((s, i) => (i === index ? next : s)),
    }));
  };
  const removeSpec = (phase: "pre" | "post", index: number) => {
    setDraft((prev) => ({
      ...prev,
      [phase]: prev[phase].filter((_, i) => i !== index),
    }));
  };

  return (
    <>
      <PageHeader drawingNo="MOL-CE-001"
        title={isNew ? "New check pack" : `Edit check pack — ${draft.name || packId}`}
        description="Dual editor: form for the common case, YAML for full control. Both save to the same versioned object. Publish is in-app versioned records — no Git file, no merge request."
        actions={
          <Button variant="ghost" onClick={onClose}>
            Back to Checks
          </Button>
        }
      />

      <Tabs
        tabs={[
          { id: "form", label: "Form" },
          { id: "yaml", label: "YAML" },
        ]}
        active={tab}
        onChange={switchTab}
        ariaLabel="Pack editor tabs"
      />

      {tab === "form" ? (
        <>
          <div style={{ marginTop: 16 }}>
            <Card title="Pack">
              <div style={{ display: "flex", gap: 12, flexWrap: "wrap" }}>
                <div style={{ minWidth: 220, flex: "1 1 220px" }}>
                  <TextField
                    id="pack-name"
                    label="Pack name"
                    value={draft.name}
                    onChange={(e) => setDraft((prev) => ({ ...prev, name: e.target.value }))}
                    autoComplete="off"
                    required
                  />
                </div>
                <div style={{ minWidth: 220, flex: "1 1 220px" }}>
                  <TextField
                    id="pack-change-type"
                    label="Change type"
                    hint="e.g. vlan_add, bgp_neighbor_add."
                    value={draft.changeType}
                    onChange={(e) => setDraft((prev) => ({ ...prev, changeType: e.target.value }))}
                    autoComplete="off"
                    required
                  />
                </div>
                <div style={{ minWidth: 200, flex: "1 1 200px" }}>
                  <Select
                    id="pack-platform"
                    label="Platform"
                    value={draft.platform}
                    options={[...CHECK_PLATFORMS]}
                    onChange={(e) => setDraft((prev) => ({ ...prev, platform: e.target.value }))}
                    required
                  />
                </div>
                <div style={{ minWidth: 200, flex: "1 1 200px" }}>
                  <TextField
                    id="pack-version"
                    label="Version"
                    value={currentVersion !== undefined ? String(currentVersion) : "— (new pack)"}
                    onChange={() => undefined}
                    disabled
                    autoComplete="off"
                  />
                </div>
              </div>
              <p className="form-note" style={{ marginTop: 8 }}>
                A published version is immutable and frozen. Editing a published pack creates a new draft version; already-approved changes keep running the version they were approved with.
              </p>
            </Card>
          </div>

          <div style={{ marginTop: 20 }}>
            <Card title="Parameters — declared once, referenced with {{ }}">
              {draft.parameters.length === 0 ? (
                <p className="form-note">No parameters declared. Add one when a check needs a value from the change (e.g. a VLAN id or a username).</p>
              ) : null}
              {draft.parameters.map((p, i) => (
                <div key={i} style={{ display: "flex", gap: 12, flexWrap: "wrap", marginBottom: 12, alignItems: "flex-end" }}>
                  <div style={{ minWidth: 180, flex: "1 1 180px" }}>
                    <TextField
                      id={`param-name-${i}`}
                      label="Parameter name"
                      value={p.name}
                      onChange={(e) =>
                        setDraft((prev) => ({
                          ...prev,
                          parameters: prev.parameters.map((pp, j) => (j === i ? { ...pp, name: e.target.value } : pp)),
                        }))
                      }
                      autoComplete="off"
                      required
                    />
                  </div>
                  <div style={{ minWidth: 160, flex: "1 1 160px" }}>
                    <Select
                      id={`param-type-${i}`}
                      label="Type"
                      value={p.type}
                      options={["ip", "number", "cidr", "string", "enum", "boolean"]}
                      onChange={(e) =>
                        setDraft((prev) => ({
                          ...prev,
                          parameters: prev.parameters.map((pp, j) => (j === i ? { ...pp, type: e.target.value as CheckParameter["type"] } : pp)),
                        }))
                      }
                    />
                  </div>
                  <div style={{ minWidth: 200, flex: "1 1 200px" }}>
                    <TextField
                      id={`param-desc-${i}`}
                      label="Description (optional)"
                      value={p.description ?? ""}
                      onChange={(e) =>
                        setDraft((prev) => ({
                          ...prev,
                          parameters: prev.parameters.map((pp, j) => (j === i ? { ...pp, description: e.target.value } : pp)),
                        }))
                      }
                      autoComplete="off"
                    />
                  </div>
                  <label style={{ display: "flex", gap: 6, alignItems: "center", paddingBottom: 8 }}>
                    <input
                      type="checkbox"
                      checked={p.required ?? false}
                      onChange={(e) =>
                        setDraft((prev) => ({
                          ...prev,
                          parameters: prev.parameters.map((pp, j) => (j === i ? { ...pp, required: e.target.checked } : pp)),
                        }))
                      }
                    />
                    Required
                  </label>
                  <Button
                    variant="ghost"
                    onClick={() =>
                      setDraft((prev) => ({ ...prev, parameters: prev.parameters.filter((_, j) => j !== i) }))
                    }
                  >
                    Remove
                  </Button>
                </div>
              ))}
              <p>
                <Button variant="ghost" onClick={() => setDraft((prev) => ({ ...prev, parameters: [...prev.parameters, blankParameter()] }))}>
                  Add parameter
                </Button>
              </p>
              <p className="form-note">
                A pack with an undeclared <code>{"{{ }}"}</code> reference is a publish-time validation error. Parameters never carry secrets — name a credential by reference, never a secret value.
              </p>
            </Card>
          </div>

          {(["pre", "post"] as const).map((phase) => (
            <div key={phase} style={{ marginTop: 20 }}>
              <h2 style={{ margin: "0 0 12px" }}>{phase === "pre" ? "Pre-checks" : "Post-checks"}</h2>
              {phase === "post" ? (
                <p className="form-note">
                  Post-checks run under <code>verify.run</code> (Step 18). They can be authored here, but compare tests (<code>no_rows_removed</code>, <code>no_rows_added</code>, <code>unchanged</code>, <code>delta</code>) cannot run until Step 18 lands.
                </p>
              ) : null}
              {draft[phase].length === 0 ? (
                <EmptyState
                  title={`No ${phase}-checks yet`}
                  description={`Add the first ${phase}-check below. Pre-checks default to block; post-checks default to halt.`}
                />
              ) : null}
              {draft[phase].map((spec, i) => (
                <div key={`${phase}-${i}`} style={{ marginBottom: 16 }}>
                  <CheckCard
                    spec={spec}
                    phase={phase}
                    parameters={draft.parameters}
                    capabilities={capabilities}
                    templates={templates}
                    onChange={(next) => updateSpec(phase, i, next)}
                    onRemove={() => removeSpec(phase, i)}
                    onResolveTemplateFields={(name) => void resolveTemplateFields(name)}
                    templateFields={templateFields[templateNameOfParse(spec.parse)] ?? []}
                    templateSource={templateSource[templateNameOfParse(spec.parse)] ?? ""}
                  />
                </div>
              ))}
              <p>
                <Button
                  onClick={() =>
                    setDraft((prev) => ({ ...prev, [phase]: [...prev[phase], blankCheckSpec(phase)] }))
                  }
                >
                  Add {phase}-check
                </Button>
              </p>
            </div>
          ))}

          {templatesError ? (
            <p className="form-error" style={{ marginTop: 12 }}>
              Could not load TextFSM templates for {draft.platform}: {templatesError} — the parse dropdown lists no templates, so textfsm checks cannot be authored until the engine answers.
            </p>
          ) : null}

          {formErrors.length > 0 ? (
            <div style={{ marginTop: 20 }}>
              <Card title="Authoring errors">
                <ul role="alert">
                  {formErrors.map((err) => (
                    <li key={err} className="form-error">
                      {err}
                    </li>
                  ))}
                </ul>
              </Card>
            </div>
          ) : null}

          <div style={{ marginTop: 20 }}>
            <Card title="Test on device — before publish">
              <p className="form-note">
                Step: test on device. Pick a lab CI (the Drones router is the standing lab target — lab by default, D-V9; a named production CI needs a change delegation and never counts as the publish gate), fill in sample parameters, and run <code>checks.pack.test</code> read-only. Each check shows expected vs observed and evidence ids, live, before you publish.
              </p>
              {isNew ? (
                <p className="form-note">Save the draft first — a test runs against a stored pack version.</p>
              ) : (
                <>
                  <div style={{ display: "flex", gap: 12, flexWrap: "wrap" }}>
                    <div style={{ minWidth: 240, flex: "1 1 240px" }}>
                      <TextField
                        id="test-target-ci"
                        label="Lab device / CI id"
                        hint="The CMDB configuration item to test against."
                        value={testTargetCiId}
                        onChange={(e) => setTestTargetCiId(e.target.value)}
                        autoComplete="off"
                        required
                      />
                    </div>
                    {draft.parameters.map((p) => (
                      <div key={p.name} style={{ minWidth: 200, flex: "1 1 200px" }}>
                        <TextField
                          id={`test-param-${p.name}`}
                          label={`Sample: ${p.name} (${p.type})`}
                          value={testParamValues[p.name] ?? ""}
                          onChange={(e) =>
                            setTestParamValues((prev) => ({ ...prev, [p.name]: e.target.value }))
                          }
                          autoComplete="off"
                        />
                      </div>
                    ))}
                  </div>
                  {testError ? <p className="form-error">{testError}</p> : null}
                  <p style={{ marginTop: 12 }}>
                    <Button onClick={() => void runTest()} disabled={testBusy || !testTargetCiId.trim()}>
                      {testBusy ? "Testing on device…" : "Test on device"}
                    </Button>
                  </p>
                  {testResult ? (
                    <>
                      <p style={{ marginTop: 12 }}>
                        Test verdict:{" "}
                        <Badge tone={testResult.verdict === "pass" ? "ok" : testResult.verdict === "fail" ? "danger" : "warning"}>
                          {verdictLabel(testResult.verdict)}
                        </Badge>{" "}
                        {testResult.message ? <span className="form-note">{testResult.message}</span> : null}
                      </p>
                      <DataTable
                        columns={TEST_RESULT_COLUMNS}
                        rows={testResult.results.map((r) => ({
                          checkName: r.checkName,
                          status: r.status,
                          reason: r.reason,
                          expected: r.expected,
                          observed: r.observed,
                          evidenceIds: r.evidenceIds ?? [],
                        }))}
                        rowKey={(r) => r.checkName}
                        searchPlaceholder="Search test results"
                        searchText={(r) => `${r.checkName} ${r.status} ${r.reason ?? ""}`}
                        emptyTitle="No test results"
                        emptyDescription="The engine returned no per-check results for this test run."
                      />
                      {blocking.length > 0 ? (
                        <p className="form-error" style={{ marginTop: 8 }}>
                          Publish is blocked: blocking check(s) failed — {blocking.join(", ")}. Fix the pack and re-test.
                        </p>
                      ) : (
                        <p className="form-note" style={{ marginTop: 8 }} role="status">
                          Publish gate: {testResult.verdict === "pass" ? "satisfied by this passing lab test (the engine re-checks on publish)." : "not yet satisfied — a passing lab test is required for block/halt packs."}
                        </p>
                      )}
                      {testResult.parseDebug ? (
                        <div style={{ marginTop: 12 }}>
                          <h4>Redacted parse debug</h4>
                          <p className="form-note">Fields/lines that failed to match, secrets removed — raw secret-bearing output is never shown.</p>
                          <pre style={{ whiteSpace: "pre-wrap", overflowX: "auto" }}>{typeof testResult.parseDebug === "string" ? testResult.parseDebug : JSON.stringify(testResult.parseDebug, null, 2)}</pre>
                        </div>
                      ) : null}
                    </>
                  ) : null}
                </>
              )}
            </Card>
          </div>

          <div style={{ marginTop: 20, display: "flex", gap: 12, flexWrap: "wrap", alignItems: "center" }}>
            <Button onClick={() => void saveDraft()} disabled={saveBusy || formErrors.length > 0}>
              {saveBusy ? "Saving…" : isNew ? "Create draft" : "Save draft"}
            </Button>
            {!isNew ? (
              <Button
                disabled={publishBusy || publishBlockedReason !== null}
                title={publishBlockedReason ?? "Publish this version — it becomes immutable and frozen."}
                onClick={() => void publish()}
              >
                {publishBusy ? "Publishing…" : "Publish version"}
              </Button>
            ) : null}
            <Button variant="ghost" onClick={onClose}>
              Cancel
            </Button>
          </div>
          {publishBlockedReason ? <p className="form-note" style={{ marginTop: 8 }}>{publishBlockedReason}</p> : null}
          {publishError ? <p className="form-error">{publishError}</p> : null}
          {saveError ? <p className="form-error">{saveError}</p> : null}
        </>
      ) : (
        <div style={{ marginTop: 16 }}>
          <Card title="Pack YAML">
            <p className="form-note">
              The same versioned object as the Form tab. Paste a pack, tweak it, switch back to Form to see it parsed. Export downloads the YAML as written — publish stores it with the version, so the editor starts from the real file.
            </p>
            <Textarea
              id="pack-yaml"
              label="Pack YAML"
              rows={24}
              value={yamlText}
              onChange={(e) => {
                setYamlText(e.target.value);
                setYamlError(null);
              }}
            />
            {yamlError ? (
              <p className="form-error" role="alert">
                YAML error: {yamlError}
              </p>
            ) : null}
            <p style={{ marginTop: 12, display: "flex", gap: 12, flexWrap: "wrap" }}>
              <Button onClick={() => switchTab("form")}>Parse into Form</Button>
              <Button variant="ghost" onClick={exportYaml}>
                Export YAML
              </Button>
              <Button
                variant="ghost"
                onClick={() => {
                  setYamlText(packVersionToYaml(draft, currentVersion));
                  setYamlError(null);
                }}
              >
                Reset to Form values
              </Button>
            </p>
          </Card>
          <div style={{ marginTop: 20, display: "flex", gap: 12, flexWrap: "wrap", alignItems: "center" }}>
            <Button
              onClick={() => void saveDraft()}
              disabled={saveBusy || formErrors.length > 0 || yamlError !== null}
            >
              {saveBusy ? "Saving…" : isNew ? "Create draft" : "Save draft"}
            </Button>
            <Button variant="ghost" onClick={onClose}>
              Cancel
            </Button>
          </div>
          {saveError ? <p className="form-error">{saveError}</p> : null}
        </div>
      )}
    </>
  );
}
