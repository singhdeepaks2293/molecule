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
import type { GenericApproval } from "../../shared/ipc";
import {
  formatDateTime,
  knowledgeStateLabel,
  knowledgeVisibilityLabel,
  PERM_KNOWLEDGE_READ,
  PERM_KNOWLEDGE_WRITE,
  PERM_RECORD_DELETE,
  type KnowledgeArticle,
  type KnowledgeLifecycleState,
  type KnowledgeRevision,
  type KnowledgeVisibility,
} from "../lib/itsmStep4";
import { step4Approvals, step4Knowledge } from "../lib/step4Api";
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

type EditFormValues = {
  title: string;
  summary: string;
  body: string;
  category: string;
  tags: string;
  visibility: string;
};

function EditArticleForm({
  article,
  onClose,
  onSubmit,
}: {
  article: KnowledgeArticle;
  onClose: () => void;
  onSubmit: (values: EditFormValues) => void;
}) {
  const form = useForm<EditFormValues>({
    initialValues: {
      title: article.revision.title,
      summary: article.revision.summary,
      body: article.revision.body,
      category: article.revision.category,
      tags: article.revision.tags.join(", "),
      visibility: article.revision.visibility,
    },
    fields: {
      title: { label: "Title", id: "kb-edit-title" },
      summary: { label: "Summary", id: "kb-edit-summary" },
      body: { label: "Body", id: "kb-edit-body" },
      category: { label: "Category", id: "kb-edit-category" },
      tags: { label: "Tags", id: "kb-edit-tags" },
      visibility: { label: "Visibility", id: "kb-edit-visibility" },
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
          Editing creates a new revision (v{article.currentVersion} → v
          {article.currentVersion + 1}). Links pin the version they used — a
          published v3 never rewrites the v2 an old incident linked to.
          {article.state === "published"
            ? " Editing a published article returns it to draft as a new version."
            : ""}
        </p>
        <TextField label="Title" required {...form.fieldProps("title")} />
        <TextField label="Summary" required {...form.fieldProps("summary")} />
        <Textarea
          label="Body"
          required
          hint="Structured text (Markdown). Rendered safely — no raw HTML is executed."
          rows={8}
          {...form.fieldProps("body")}
        />
        <TextField label="Category" required {...form.fieldProps("category")} />
        <TextField label="Tags" hint="Comma-separated tags." {...form.fieldProps("tags")} />
        <Select
          label="Visibility"
          required
          options={[
            { value: "internal", label: "Internal only" },
            { value: "requester-visible", label: "Requester-visible (self-service base)" },
          ]}
          {...form.fieldProps("visibility")}
        />
        <p className="form-note">
          The engine keeps no change-note column — the new revision records
          the new title, summary, body, category, tags and visibility, with
          the author and timestamp.
        </p>
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={requestClose}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            Save new revision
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

function FeedbackForm({
  onClose,
  onSubmit,
}: {
  onClose: () => void;
  onSubmit: (helpful: boolean, note: string) => void;
}) {
  const [helpful, setHelpful] = useState(true);
  const [note, setNote] = useState("");
  return (
    <form
      onSubmit={(e) => {
        e.preventDefault();
        onSubmit(helpful, note);
      }}
      noValidate
    >
      <Select
        id="kb-feedback-helpful"
        label="Was this article helpful?"
        required
        options={[
          { value: "yes", label: "Yes — helpful" },
          { value: "no", label: "No — not helpful" },
        ]}
        value={helpful ? "yes" : "no"}
        onChange={(e) => setHelpful(e.target.value === "yes")}
      />
      <Textarea
        id="kb-feedback-note"
        label="Feedback note"
        hint="Optional note for the author and reviewer."
        rows={3}
        value={note}
        onChange={(e) => setNote(e.target.value)}
      />
      <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
        <Button type="button" onClick={onClose}>
          Cancel
        </Button>
        <Button variant="primary" type="submit">
          Submit feedback
        </Button>
      </div>
    </form>
  );
}

/** Publish needs a reviewer distinct from the author (SoD).
 *  When an approval was requested and approved, its id is
 *  passed so the publish call checks it. */
function PublishForm({
  article,
  approvedApprovalId,
  onClose,
  onSubmit,
}: {
  article: KnowledgeArticle;
  approvedApprovalId: string | null;
  onClose: () => void;
  onSubmit: (reviewerId: string) => void;
}) {
  const form = useForm<{ reviewerId: string }>({
    initialValues: { reviewerId: article.revision.reviewerId ?? "" },
    fields: { reviewerId: { label: "Reviewer (username)", id: "kb-publish-reviewer" } },
    validators: {
      reviewerId: combineValidators(
        required("A reviewer is required."),
        (v) =>
          v.trim() === article.revision.authorId
            ? "The reviewer must differ from the author (separation of duties)."
            : undefined,
      ),
    },
    onSubmit: (v) => onSubmit(v.reviewerId.trim()),
  });
  const unsaved = useUnsavedChanges(form.dirty);
  return (
    <>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <p className="form-note" role="note">
          Publication requires a reviewer distinct from the author (
          {article.revision.authorId}). The reviewer must be an existing
          user.
          {approvedApprovalId
            ? ` Approval ${approvedApprovalId} was approved and will be passed to the publish call.`
            : ""}
        </p>
        <TextField
          label="Reviewer (username)"
          required
          hint="An existing user other than the author."
          placeholder="deepak"
          {...form.fieldProps("reviewerId")}
        />
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={() => unsaved.requestLeave(onClose)}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            Publish article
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

function LinkRecordForm({
  onClose,
  onSubmit,
}: {
  onClose: () => void;
  onSubmit: (targetType: string, targetId: string) => void;
}) {
  const form = useForm<{ targetType: string; targetId: string }>({
    initialValues: { targetType: "incident", targetId: "" },
    fields: {
      targetType: { label: "Record type", id: "kb-link-type" },
      targetId: { label: "Record number", id: "kb-link-id" },
    },
    validators: {
      targetType: required("A record type is required."),
      targetId: required("A record number is required."),
    },
    onSubmit: (v) => onSubmit(v.targetType, v.targetId.trim()),
  });
  const unsaved = useUnsavedChanges(form.dirty);
  return (
    <>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <Select
          label="Record type"
          required
          options={[
            { value: "incident", label: "Incident" },
            { value: "problem", label: "Problem" },
            { value: "change", label: "Change" },
            { value: "request", label: "Service request" },
            { value: "ci", label: "Configuration item" },
          ]}
          {...form.fieldProps("targetType")}
        />
        <TextField
          label="Record number"
          required
          hint="e.g. INC-000001, PRB-000001, CHG-000001, REQ-000001, CI-000001."
          {...form.fieldProps("targetId")}
        />
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={() => unsaved.requestLeave(onClose)}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            Link record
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

function DeleteArticleForm({
  article,
  onClose,
  onSubmit,
}: {
  article: KnowledgeArticle;
  onClose: () => void;
  onSubmit: (reason: string) => void;
}) {
  const form = useForm<{ reason: string; typed: string }>({
    initialValues: { reason: "", typed: "" },
    fields: {
      reason: { label: "Reason for deletion", id: "kb-delete-reason" },
      typed: { label: `Type “${article.number}” to confirm`, id: "kb-delete-typed" },
    },
    validators: {
      reason: required("A reason is required."),
      typed: (v) =>
        v.trim() === article.number ? undefined : `Type ${article.number} exactly to confirm deletion.`,
    },
    onSubmit: (v) => onSubmit(v.reason),
  });
  const unsaved = useUnsavedChanges(form.dirty);
  return (
    <>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <p className="form-note" role="note">
          This soft-deletes the article record (it is excluded from lists
          and search). The number is never reused. Links pinning this
          version keep their history.
        </p>
        <Textarea label="Reason for deletion" required rows={3} {...form.fieldProps("reason")} />
        <TextField
          label={`Type “${article.number}” to confirm`}
          required
          placeholder={article.number}
          {...form.fieldProps("typed")}
        />
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={() => unsaved.requestLeave(onClose)}>
            Cancel
          </Button>
          <Button variant="danger" type="submit" loading={form.isSubmitting}>
            Delete article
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

export function KnowledgeDetailPage({ number }: { number: string }) {
  const { notify } = useToast();
  const [article, setArticle] = useState<KnowledgeArticle | null>(null);
  const [revisions, setRevisions] = useState<KnowledgeRevision[]>([]);
  const [pendingApproval, setPendingApproval] = useState<GenericApproval | null>(null);
  const [approvedApproval, setApprovedApproval] = useState<GenericApproval | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [action, setAction] = useState<string | null>(null);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [busy, setBusy] = useState(false);
  const [tab, setTab] = useState("article");
  const [unavailable, setUnavailable] = useState<string[]>([]);
  const loadGuard = useKnowledgeLoad();

  const canRead = isDesignPreview || hasPermission(PERM_KNOWLEDGE_READ);
  const canWrite = isDesignPreview || hasPermission(PERM_KNOWLEDGE_WRITE);
  const canDelete = isDesignPreview || hasPermission(PERM_RECORD_DELETE);

  const load = useCallback(async () => {
    const ticket = loadGuard.begin();
    setLoading(true);
    const res = await step4Knowledge.get(number);
    if (!res.ok) {
      // Failed refresh keeps the last-good article labelled stale;
      // first-load failure is unavailable, never empty.
      if (!loadGuard.fail(ticket)) setError(res.error);
      setLoading(false);
      return;
    }
    if (!loadGuard.succeed(ticket)) return;
    setError(null);
    setArticle(res.data);
    const missing: string[] = [];
    const revRes = await step4Knowledge.listRevisions({ number });
    if (revRes.ok) setRevisions(revRes.data);
    else missing.push("revision history");
    /* An approval requested for this article gates publication:
     *  while one is pending, Publish stays disabled; an approved
     *  one is passed as approvalId so the publish call checks it. */
    const apRes = await step4Approvals.list({ recordType: "knowledge" });
    if (apRes.ok) {
      const mine = apRes.data.rows.filter((a) => a.recordId === res.data.id);
      setPendingApproval(mine.find((a) => a.state === "pending") ?? null);
      setApprovedApproval(mine.find((a) => a.state === "approved") ?? null);
    } else missing.push("approvals");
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
      return true;
    }
    setBusy(true);
    const res = await call();
    setBusy(false);
    if (!res.ok) {
      if (res.error?.code === "CONFLICT") {
        notify(
          "error",
          "This article was modified since it was loaded. Reloading with the latest version — please retry.",
        );
        await load();
      } else {
        notify("error", safeKnowledgeError(res.error));
      }
      return false;
    }
    notify("success", label);
    setAction(null);
    await load();
    return true;
  };

  /* Knowledge has no generic transition: each move is its own
   *  engine method. Publish needs a reviewer distinct from the
   *  author (SoD) and, when an approval was requested, the approved
   *  approval id — publishing while one is pending would bypass
   *  it, so the button stays disabled until it is decided. Expire
   *  works only from published; archive from any non-archived
   *  state. */
  const offeredActions = useMemo(() => {
    if (!article) return [] as Array<"submit" | "request-approval" | "publish" | "expire" | "archive">;
    switch (article.state) {
      case "draft":
        return ["submit"];
      case "review":
        return ["request-approval", "publish"];
      case "published":
        return ["expire", "archive"];
      case "expired":
        return ["archive"];
      case "archived":
      default:
        return [];
    }
  }, [article]);

  if (!canRead && !isDesignPreview) {
    return (
      <KnowledgeWorkspace view="detail">
        <PageHeader drawingNo={number} title={`Article ${number}`} description="Article detail." />
        <ErrorState
          title="You don't have permission to view knowledge articles"
          description="Your account does not have the itsm.knowledge:read permission."
          details="Missing permission: itsm.knowledge:read"
        />
      </KnowledgeWorkspace>
    );
  }

  if (!article) {
    return (
      <KnowledgeWorkspace view="detail">
        <PageHeader drawingNo={number} title={`Article ${number}`} description="Loading article…" />
        {loading ? (
          <>
            <LoadingState label="Loading article…" />
            <Skeleton lines={6} label="Loading article" />
          </>
        ) : (
          <ErrorState
            title={
              error?.code === "PERMISSION_DENIED"
                ? "You don't have permission to view knowledge articles"
                : "Could not load article"
            }
            description={error ? safeKnowledgeError(error) : "The article could not be loaded."}
            onRetry={() => void load()}
          />
        )}
      </KnowledgeWorkspace>
    );
  }

  const state = article.state;
  const publishBlocked =
    state === "review" && pendingApproval
      ? `Approval ${pendingApproval.id} is still pending — decide it first (or revoke it). Publishing now would bypass the approval.`
      : null;

  return (
    <KnowledgeWorkspace view="detail">
      <header className="detail-header">
        <div className="detail-header-main">
          <button type="button" className="detail-back" onClick={() => navigate("/app/knowledge")}>
            Back to knowledge
          </button>
          <p className="detail-eyebrow">{number}</p>
          <div className="detail-title-row">
            <h1 className="detail-title">{`${article.number} — ${article.revision.title}`}</h1>
            <span className="detail-state">
              <Badge tone={stateTone(state)}>{knowledgeStateLabel(state)}</Badge>
            </span>
          </div>
          {article.revision.summary ? (
            <p className="detail-description">{article.revision.summary}</p>
          ) : null}
        </div>
        <div className="detail-meta">
          <span>v{article.currentVersion}</span>
        </div>
      </header>
      {isDesignPreview ? (
        <p className="form-note" role="note">
          <Badge tone="info">Design preview data — not real operational data</Badge>
        </p>
      ) : null}
      <KnowledgeStaleBanner staleSince={loadGuard.staleSince} />
      {unavailable.length > 0 ? (
        <p className="form-note" role="alert">
          Unavailable from the engine: {unavailable.join(", ")}. Those
          sections are not empty — they could not be loaded, so
          publication gating may be incomplete.
        </p>
      ) : null}

      <Card title="Lifecycle actions">
        {!canWrite ? (
          <p className="form-note">
            You have read-only access to this article (missing permission:
            itsm.knowledge:write). Actions below are disabled.
          </p>
        ) : null}
        {state === "archived" ? (
          <p className="form-note">
            This version is Archived (terminal for this version). A new
            revision starts as a fresh draft.
          </p>
        ) : null}
        <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
          {offeredActions.map((act) => {
            if (act === "submit") {
              return (
                <Button
                  key={act}
                  disabled={!canWrite || busy}
                  title={!canWrite ? "Requires the itsm.knowledge:write permission." : undefined}
                  onClick={() =>
                    void runMutation("Article submitted for review.", () =>
                      step4Knowledge.submitForReview({ number: article.number }),
                    )
                  }
                >
                  Submit for review
                </Button>
              );
            }
            if (act === "request-approval") {
              return (
                <Button
                  key={act}
                  disabled={!canWrite || busy || pendingApproval !== null}
                  title={
                    !canWrite
                      ? "Requires the itsm.knowledge:write permission."
                      : pendingApproval
                        ? `Approval ${pendingApproval.id} is already pending for this article.`
                        : "Create an approval instance for this article — publication then requires that approval."
                  }
                  onClick={() =>
                    void runMutation("Approval requested.", () =>
                      step4Knowledge.requestApproval({ number: article.number }),
                    )
                  }
                >
                  Request approval…
                </Button>
              );
            }
            if (act === "publish") {
              return (
                <Button
                  key={act}
                  disabled={!canWrite || busy || publishBlocked !== null}
                  title={
                    !canWrite
                      ? "Requires the itsm.knowledge:write permission."
                      : publishBlocked ?? "Publication requires a reviewer distinct from the author."
                  }
                  onClick={() => setAction("publish")}
                >
                  Publish…
                </Button>
              );
            }
            if (act === "expire") {
              return (
                <Button
                  key={act}
                  disabled={!canWrite || busy}
                  title={!canWrite ? "Requires the itsm.knowledge:write permission." : "Only a published article can expire."}
                  onClick={() =>
                    void runMutation("Article expired.", () =>
                      step4Knowledge.expire({ number: article.number }),
                    )
                  }
                >
                  Expire
                </Button>
              );
            }
            return (
              <Button
                key={act}
                variant="danger"
                disabled={!canWrite || busy}
                title={!canWrite ? "Requires the itsm.knowledge:write permission." : undefined}
                onClick={() =>
                  void runMutation("Article archived.", () =>
                    step4Knowledge.archive({ number: article.number }),
                  )
                }
              >
                Archive
              </Button>
            );
          })}
          <Button
            disabled={!canWrite || busy}
            title={!canWrite ? "Requires the itsm.knowledge:write permission." : undefined}
            onClick={() => setAction("edit")}
          >
            Edit (new revision)…
          </Button>
          <Button
            disabled={busy}
            title="Feedback is recorded as counts plus an optional note; no voter identity is stored beyond audit."
            onClick={() => setAction("feedback")}
          >
            Give feedback…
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
          Only the legal next actions from {knowledgeStateLabel(state)} are
          offered
          {offeredActions.length > 0
            ? `: ${offeredActions.join(", ")}.`
            : "."}{" "}
          Publication requires a reviewer distinct from the author, and an
          approval instance when policy requires it. Nothing auto-publishes.
          {pendingApproval ? ` Approval ${pendingApproval.id} is pending for this article.` : ""}
          {approvedApproval ? ` Approval ${approvedApproval.id} was approved and will be passed to the publish call.` : ""}
        </p>
      </Card>

      <div style={{ marginTop: 20 }}>
        <Tabs
          ariaLabel="Article sections"
          active={tab}
          onChange={setTab}
          tabs={[
            { id: "article", label: "Article" },
            { id: "revisions", label: `Revision history (${revisions.length})` },
            { id: "feedback", label: `Feedback (${article.helpfulVotes + article.notHelpfulVotes})` },
            { id: "linked", label: "Linked records" },
          ]}
        />
      </div>

      {tab === "article" ? (
        <div className="detail-grid" style={{ marginTop: 20 }}>
          <div className="detail-main">
            <Card className="detail-panel" title={`Article (v${article.currentVersion})`}>
              <div style={{ whiteSpace: "pre-wrap" }}>{article.revision.body}</div>
            </Card>
          </div>
          <aside className="detail-aside">
          <KnowledgeSecondary title="Details" defaultOpen>
            <dl className="meta-list">
              <div><dt>Number</dt><dd className="mono">{article.number}</dd></div>
              <div><dt>State</dt><dd><Badge tone={stateTone(state)}>{knowledgeStateLabel(state)}</Badge></dd></div>
              <div><dt>Visibility</dt><dd>{knowledgeVisibilityLabel(article.revision.visibility)}</dd></div>
              <div><dt>Category</dt><dd className="mono">{article.revision.category}</dd></div>
              <div><dt>Tags</dt><dd>{article.revision.tags.length > 0 ? article.revision.tags.join(", ") : "—"}</dd></div>
              <div><dt>Author</dt><dd>{article.revision.authorId}</dd></div>
              <div><dt>Reviewer</dt><dd>{article.revision.reviewerId ?? "Not assigned yet"}</dd></div>
              <div><dt>Helpful / not helpful</dt><dd>{article.helpfulVotes} / {article.notHelpfulVotes}</dd></div>
              <div>
                <dt>Review</dt>
                <dd>
                  {article.reviewOverdue ? (
                    <Badge tone="warning">Review overdue</Badge>
                  ) : article.revision.reviewDueAt ? (
                    `Due ${formatDateTime(article.revision.reviewDueAt)}`
                  ) : (
                    "No review date set"
                  )}
                  {article.revision.publishedAt ? ` — published ${formatDateTime(article.revision.publishedAt)}` : ""}
                </dd>
              </div>
              <div><dt>Created</dt><dd>{formatDateTime(article.createdAt)} by {article.createdBy}</dd></div>
              <div><dt>Updated</dt><dd>{formatDateTime(article.updatedAt)} by {article.updatedBy}</dd></div>
            </dl>
          </KnowledgeSecondary>
          </aside>
        </div>
      ) : null}

      {tab === "revisions" ? (
        <div style={{ marginTop: 20 }}>
          <Card title="Revision history">
            {revisions.length === 0 ? (
              <p className="form-note">No revisions recorded.</p>
            ) : (
              <ol>
                {[...revisions]
                  .sort((a, b) => b.version - a.version)
                  .map((r) => (
                    <li key={r.version} style={{ marginBottom: 12 }}>
                      <strong>v{r.version} — {r.title}</strong>{" "}
                      {r.version === article.currentVersion ? <Badge tone="info">Current</Badge> : null}
                      <Badge tone="muted">{knowledgeStateLabel(r.state)}</Badge>
                      <p>
                        {r.summary}
                      </p>
                      <p className="form-note">
                        By {r.authorId}, {formatDateTime(r.createdAt)}
                        {r.reviewerId ? ` · reviewed by ${r.reviewerId}` : ""}
                        {r.publishedAt ? ` · published ${formatDateTime(r.publishedAt)}` : ""}
                        {r.reviewDueAt ? ` · review due ${formatDateTime(r.reviewDueAt)}` : ""}
                      </p>
                    </li>
                  ))}
              </ol>
            )}
          </Card>
        </div>
      ) : null}

      {tab === "feedback" ? (
        <div style={{ marginTop: 20 }}>
          <Card title="Feedback">
            <p>
              Helpful: {article.helpfulVotes} · Not helpful:{" "}
              {article.notHelpfulVotes}
            </p>
            <p className="form-note">
              Feedback is counts only — the engine records a helpful /
              not-helpful vote and an optional note for the author, but
              there is no list of feedback notes to show. Use “Give
              feedback…” to record a vote.
            </p>
          </Card>
        </div>
      ) : null}

      {tab === "linked" ? (
        <div style={{ marginTop: 20 }}>
          <Card
            title="Linked records"
            actions={
              <Button
                disabled={!canWrite || busy}
                title={!canWrite ? "Requires the itsm.knowledge:write permission." : undefined}
                onClick={() => setAction("link-record")}
              >
                Link record…
              </Button>
            }
          >
            {article.links.length === 0 ? (
              <p className="form-note">
                No records linked. Links pin the article version they used.
              </p>
            ) : (
              <ul>
                {article.links.map((l) => (
                  <li key={l.id}>
                    <span className="mono">{l.targetType}</span>{" "}
                    <span className="mono">{l.targetId}</span>{" "}
                    <span className="form-note">
                      (article v{l.articleVersion}, by {l.createdBy},{" "}
                      {formatDateTime(l.createdAt)})
                    </span>
                  </li>
                ))}
              </ul>
            )}
          </Card>
        </div>
      ) : null}

      {action === "edit" ? (
        <Dialog title={`Edit ${article.number} (new revision)`} onClose={() => setAction(null)} size="large">
          <EditArticleForm
            article={article}
            onClose={() => setAction(null)}
            onSubmit={async (values) => {
              const tags = values.tags.split(",").map((t) => t.trim()).filter(Boolean);
              await runMutation("Article saved as a new revision.", () =>
                step4Knowledge.update({
                  number: article.number,
                  title: values.title.trim(),
                  summary: values.summary.trim(),
                  body: values.body.trim(),
                  category: values.category.trim(),
                  tags,
                  visibility: values.visibility as KnowledgeVisibility,
                }),
              );
            }}
          />
        </Dialog>
      ) : null}

      {action === "publish" ? (
        <Dialog title={`Publish ${article.number}?`} onClose={() => setAction(null)}>
          <PublishForm
            article={article}
            approvedApprovalId={approvedApproval?.id ?? null}
            onClose={() => setAction(null)}
            onSubmit={async (reviewerId) => {
              await runMutation("Article published.", () =>
                step4Knowledge.publish({
                  number: article.number,
                  reviewerId,
                  approvalId: approvedApproval?.id,
                }),
              );
            }}
          />
        </Dialog>
      ) : null}

      {action === "link-record" ? (
        <Dialog title="Link a record" onClose={() => setAction(null)}>
          <LinkRecordForm
            onClose={() => setAction(null)}
            onSubmit={async (targetType, targetId) => {
              await runMutation("Record linked.", () =>
                step4Knowledge.linkRecord({
                  number: article.number,
                  targetType,
                  targetId,
                }),
              );
            }}
          />
        </Dialog>
      ) : null}

      {action === "feedback" ? (
        <Dialog title="Give feedback" onClose={() => setAction(null)}>
          <FeedbackForm
            onClose={() => setAction(null)}
            onSubmit={async (helpful, note) => {
              await runMutation("Feedback recorded.", () =>
                step4Knowledge.addFeedback({
                  number: article.number,
                  helpful,
                  note: note.trim() || undefined,
                }),
              );
            }}
          />
        </Dialog>
      ) : null}

      {confirmDelete ? (
        <Dialog title={`Delete article ${article.number}?`} onClose={() => setConfirmDelete(false)}>
          <DeleteArticleForm
            article={article}
            onClose={() => setConfirmDelete(false)}
            onSubmit={(reason) => {
              setConfirmDelete(false);
              void runMutation(`Article ${article.number} deleted.`, () =>
                step4Knowledge.delete({ number: article.number, reason }),
              ).then((okResult) => {
                if (okResult) navigate("/app/knowledge");
              });
            }}
          />
        </Dialog>
      ) : null}
    </KnowledgeWorkspace>
  );
}
