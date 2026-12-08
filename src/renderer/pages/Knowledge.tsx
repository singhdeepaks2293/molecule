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
import type { ApiError } from "../../shared/ipc";
import {
  formatDateTime,
  KNOWLEDGE_STATES,
  knowledgeStateLabel,
  knowledgeVisibilityLabel,
  PERM_KNOWLEDGE_READ,
  PERM_KNOWLEDGE_WRITE,
  PREVIEW_KNOWLEDGE,
  type KnowledgeArticle,
  type KnowledgeLifecycleState,
  type KnowledgeVisibility,
} from "../lib/itsmStep4";
import { step4Knowledge } from "../lib/step4Api";
import {
  KnowledgeSecondary,
  KnowledgeStaleBanner,
  KnowledgeWorkspace,
  safeKnowledgeError,
  useKnowledgeLoad,
} from "./KnowledgeWorkspace";

function stateTone(s: KnowledgeLifecycleState): "info" | "warning" | "ok" | "muted" {
  switch (s) {
    case "draft":
      return "info";
    case "review":
      return "warning";
    case "published":
      return "ok";
    case "archived":
    case "expired":
      return "muted";
    default:
      return "warning";
  }
}

type CreateFormValues = {
  title: string;
  summary: string;
  body: string;
  category: string;
  tags: string;
  visibility: string;
};

function CreateArticleForm({
  onClose,
  onSubmit,
}: {
  onClose: () => void;
  onSubmit: (values: CreateFormValues) => void;
}) {
  const form = useForm<CreateFormValues>({
    initialValues: {
      title: "",
      summary: "",
      body: "",
      category: "",
      tags: "",
      visibility: "internal",
    },
    fields: {
      title: { label: "Title", id: "kb-title" },
      summary: { label: "Summary", id: "kb-summary" },
      body: { label: "Body", id: "kb-body" },
      category: { label: "Category", id: "kb-category" },
      tags: { label: "Tags", id: "kb-tags" },
      visibility: { label: "Visibility", id: "kb-visibility" },
    },
    validators: {
      title: combineValidators(
        required("A title is required."),
        maxLength(200, "Title must be at most 200 characters."),
      ),
      summary: required("A summary is required."),
      body: required("The article body is required."),
      category: required("A category is required."),
    },
    onSubmit,
  });
  const unsaved = useUnsavedChanges(form.dirty);
  const requestClose = () => unsaved.requestLeave(onClose);

  return (
    <>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <p className="form-note" role="note">
          New articles start as drafts. Publication requires a reviewer
          distinct from the author (separation of duties) and creates a
          new version — a published v3 never rewrites the v2 an old
          incident linked to.
        </p>
        <TextField
          label="Title"
          required
          hint="Short, searchable title (at most 200 characters)."
          {...form.fieldProps("title")}
        />
        <TextField
          label="Summary"
          required
          hint="One or two sentences shown in search results."
          {...form.fieldProps("summary")}
        />
        <Textarea
          label="Body"
          required
          hint="Structured text (Markdown). Rendered safely — no raw HTML is executed."
          rows={8}
          {...form.fieldProps("body")}
        />
        <TextField
          label="Category"
          required
          hint="e.g. network.link-down."
          {...form.fieldProps("category")}
        />
        <TextField
          label="Tags"
          hint="Optional comma-separated tags."
          {...form.fieldProps("tags")}
        />
        <Select
          label="Visibility"
          required
          options={[
            { value: "internal", label: "Internal only" },
            { value: "requester-visible", label: "Requester-visible (self-service base)" },
          ]}
          hint="An internal-only article is never shown to a requester, even by search."
          {...form.fieldProps("visibility")}
        />
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={requestClose}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            Create draft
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

export function KnowledgePage() {
  const { notify } = useToast();
  const [realRows, setRealRows] = useState<KnowledgeArticle[]>([]);
  const [previewRows, setPreviewRows] = useState<KnowledgeArticle[]>(
    isDesignPreview ? PREVIEW_KNOWLEDGE : [],
  );
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [dialogOpen, setDialogOpen] = useState(false);
  const [selectedKeys, setSelectedKeys] = useState<string[]>([]);
  const [loaded, setLoaded] = useState(isDesignPreview);
  const loadGuard = useKnowledgeLoad();

  const canRead = isDesignPreview || hasPermission(PERM_KNOWLEDGE_READ);
  const canWrite = isDesignPreview || hasPermission(PERM_KNOWLEDGE_WRITE);
  const rows = isDesignPreview ? previewRows : realRows;

  const load = useCallback(async () => {
    const ticket = loadGuard.begin();
    setLoading(true);
    const res = await step4Knowledge.list();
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

  const submitCreate = async (values: CreateFormValues) => {
    const tags = values.tags.split(",").map((t) => t.trim()).filter(Boolean);
    if (isDesignPreview) {
      const now = new Date().toISOString();
      const number = `KB-${String(previewRows.length + 1).padStart(6, "0")}`;
      setPreviewRows((prev) => [
        {
          ...PREVIEW_KNOWLEDGE[0],
          id: `preview-kb-${prev.length + 1}`,
          number,
          currentVersion: 1,
          state: "draft",
          visibility: values.visibility as KnowledgeVisibility,
          createdBy: "preview-admin",
          createdAt: now,
          updatedBy: "preview-admin",
          updatedAt: now,
          deletedAt: null,
          deletedBy: null,
          revision: {
            id: `preview-kb-rev-${prev.length + 1}`,
            articleId: `preview-kb-${prev.length + 1}`,
            version: 1,
            title: values.title,
            summary: values.summary,
            body: values.body,
            category: values.category,
            tags,
            visibility: values.visibility as KnowledgeVisibility,
            state: "draft",
            authorId: "preview-admin",
            reviewerId: null,
            reviewDueAt: null,
            publishedAt: null,
            createdAt: now,
          },
          helpfulVotes: 0,
          notHelpfulVotes: 0,
          reviewOverdue: false,
          links: [],
          customFields: {},
        },
        ...prev,
      ]);
      notify("success", "Preview only — no backend change was made");
      setDialogOpen(false);
      navigate(`/app/knowledge/${number}`);
      return;
    }
    const res = await step4Knowledge.create({
      title: values.title.trim(),
      summary: values.summary.trim(),
      body: values.body.trim(),
      category: values.category.trim(),
      tags: tags.length > 0 ? tags : undefined,
      visibility: values.visibility as KnowledgeVisibility,
    });
    if (!res.ok) {
      notify("error", safeKnowledgeError(res.error));
      return;
    }
    notify("success", `Article ${res.data.number} created as a draft.`);
    setDialogOpen(false);
    navigate(`/app/knowledge/${res.data.number}`);
  };

  const categoryOptions = useMemo(() => {
    const values = new Set<string>();
    rows.forEach((r) => values.add(r.revision.category));
    return [...values].sort();
  }, [rows]);

  const columns: Column<KnowledgeArticle>[] = [
    {
      key: "number",
      header: "Number",
      sortable: true,
      sortValue: (r) => r.number,
      render: (r) => (
        <button
          type="button"
          className="link-button mono"
          onClick={() => navigate(`/app/knowledge/${r.number}`)}
        >
          {r.number}
        </button>
      ),
    },
    {
      key: "title",
      header: "Title",
      sortable: true,
      sortValue: (r) => r.revision.title,
      render: (r) => r.revision.title,
    },
    {
      key: "state",
      header: "State",
      sortable: true,
      sortValue: (r) => r.state,
      render: (r) => (
        <Badge tone={stateTone(r.state)}>
          {knowledgeStateLabel(r.state)}
        </Badge>
      ),
    },
    {
      key: "category",
      header: "Category",
      sortable: true,
      sortValue: (r) => r.revision.category,
      hideable: true,
      render: (r) => <span className="mono">{r.revision.category}</span>,
    },
    {
      key: "visibility",
      header: "Visibility",
      sortable: true,
      sortValue: (r) => r.visibility,
      hideable: true,
      render: (r) => knowledgeVisibilityLabel(r.visibility),
    },
    {
      key: "helpful",
      header: "Helpful",
      sortable: true,
      sortValue: (r) => r.helpfulVotes - r.notHelpfulVotes,
      hideable: true,
      render: (r) => `${r.helpfulVotes} / ${r.notHelpfulVotes}`,
    },
    {
      key: "review",
      header: "Review due",
      sortable: true,
      sortValue: (r) => r.revision.reviewDueAt ?? "",
      hideable: true,
      render: (r) =>
        r.reviewOverdue ? (
          <Badge tone="warning">Review overdue</Badge>
        ) : r.revision.reviewDueAt ? (
          formatDateTime(r.revision.reviewDueAt)
        ) : (
          "—"
        ),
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
    <KnowledgeWorkspace view="ledger">
      <PageHeader drawingNo="MOL-KB-001"
        title="Knowledge"
        description="Reusable, searchable answers and procedures. Articles are versioned and FTS5-indexed; links pin the version they used. An article past its review date is flagged review-overdue, never silently unpublished."
        actions={
          <>
          <Button onClick={() => void load()} disabled={loading}>
            Refresh
          </Button>
          <Button
            variant="primary"
            disabled={!canWrite}
            title={canWrite ? undefined : "Requires the itsm.knowledge:write permission."}
            onClick={() => setDialogOpen(true)}
          >
            New article
          </Button>
          </>
        }
      />
      <KnowledgeStaleBanner staleSince={loadGuard.staleSince} />
      <KnowledgeSecondary title="Ledger scope — at most 200 articles, total unknown">
        <p className="form-note" style={{ margin: 0 }}>
          {loaded
            ? `${rows.length} article${rows.length === 1 ? "" : "s"} loaded — the engine returns at most 200 and reports no global total, so the total is unknown; search, filters and sorting cover loaded rows only.`
            : "Knowledge total unknown until the ledger loads."}
        </p>
      </KnowledgeSecondary>
      {isDesignPreview ? (
        <p className="form-note" role="note">
          <Badge tone="info">Design preview data — not real operational data</Badge>
        </p>
      ) : null}
      {!canRead && !isDesignPreview ? (
        <ErrorState
          title="You don't have permission to view knowledge articles"
          description="Your account does not have the itsm.knowledge:read permission."
          details="Missing permission: itsm.knowledge:read"
        />
      ) : loading && !loaded ? (
        <>
          <LoadingState label="Loading articles…" />
          <Skeleton lines={4} label="Loading articles" />
        </>
      ) : error ? (
        <ErrorState
          title={
            error.code === "PERMISSION_DENIED"
              ? "You don't have permission to view knowledge articles"
              : "Could not load articles"
          }
          description={safeKnowledgeError(error)}
          onRetry={() => void load()}
        />
      ) : (
        <DataTable<KnowledgeArticle>
          columns={columns}
          rows={rows}
          rowKey={(r) => r.number}
          searchPlaceholder="Search articles"
          searchText={(r) =>
            `${r.number} ${r.revision.title} ${r.revision.summary} ${r.revision.body} ${r.revision.category} ${r.revision.tags.join(" ")}`
          }
          emptyTitle="No articles yet"
          emptyDescription="No knowledge articles exist yet. Create the first draft — or create one from an incident or problem resolution, pre-filled from the resolution notes."
          emptyAction={
            canWrite ? (
              <Button variant="primary" onClick={() => setDialogOpen(true)}>
                New article
              </Button>
            ) : undefined
          }
          filters={[
            {
              key: "state",
              label: "State",
              options: KNOWLEDGE_STATES.map((s) => ({
                value: s,
                label: knowledgeStateLabel(s as KnowledgeLifecycleState),
              })),
              getValue: (r) => r.state,
            },
            {
              key: "category",
              label: "Category",
              options: categoryOptions,
              getValue: (r) => r.revision.category,
            },
            {
              key: "visibility",
              label: "Visibility",
              options: [
                { value: "internal", label: "Internal only" },
                { value: "requester-visible", label: "Requester-visible" },
              ],
              getValue: (r) => r.visibility,
            },
            // No tag filter: the shared filter matches one value per row,
            // so it could only match an article's first tag. Tags are
            // covered by the search box instead.
          ]}
          selectable
          selectedKeys={selectedKeys}
          onSelectionChange={setSelectedKeys}
        />
      )}
      {dialogOpen ? (
        <Dialog title="New article" onClose={() => setDialogOpen(false)} size="large">
          <CreateArticleForm onClose={() => setDialogOpen(false)} onSubmit={submitCreate} />
        </Dialog>
      ) : null}
    </KnowledgeWorkspace>
  );
}
