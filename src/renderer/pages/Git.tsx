import { useCallback, useEffect, useRef, useState } from "react";
import {
  Badge,
  Button,
  Card,
  PageHeader,
  Select,
  Tabs,
  TextField,
  Textarea,
  type BadgeTone,
} from "../components/primitives";
import { ConfirmDialog, EmptyState, ErrorState, LoadingState } from "../components/feedback";
import { getApi, hasPermission } from "../lib/api";
import { navigate } from "../lib/router";
import { useToast } from "../lib/toast";

/**
 * #78 Git module GUI (plan v2 §11): repo list + detail browse
 * over the §5 RPC surface. The clone panel reflects the engine's
 * #34 T2 transport posture: a live clone URL only when smart HTTP
 * is enabled, otherwise the engine's own reason — never a dead URL.
 * Honest states throughout: unavailable / empty / archived /
 * ambiguous / truncated / binary are named, never faked, and raw
 * engine errors are never rendered (stable category copy only).
 *
 * Response shapes are normalised tolerantly (camelCase documented
 * in docs/schema/09-git.md; snake_case aliases accepted) because
 * the engine slice lands in parallel — unknown/missing fields
 * render as "—" / unknown, never as invented values.
 */

type AnyObj = Record<string, any>;

const SLUG_RE = /^[a-z0-9][a-z0-9._-]{1,63}$/;

/* ---------- tolerant field access ---------- */

function str(o: AnyObj | null | undefined, ...keys: string[]): string | null {
  if (!o) return null;
  for (const k of keys) {
    const v = o[k];
    if (typeof v === "string" && v !== "") return v;
    if (typeof v === "number") return String(v);
  }
  return null;
}
function num(o: AnyObj | null | undefined, ...keys: string[]): number | null {
  if (!o) return null;
  for (const k of keys) if (typeof o[k] === "number") return o[k];
  return null;
}
function bool(o: AnyObj | null | undefined, ...keys: string[]): boolean | null {
  if (!o) return null;
  for (const k of keys) if (typeof o[k] === "boolean") return o[k];
  return null;
}
function arr(data: any, ...keys: string[]): AnyObj[] {
  if (Array.isArray(data)) return data;
  if (data && typeof data === "object") {
    for (const k of keys) if (Array.isArray(data[k])) return data[k];
  }
  return [];
}
function nextCursor(data: any): string | null {
  return str(data, "nextCursor", "next_cursor", "cursor");
}
function fmtBytes(n: number | null): string {
  if (n === null) return "—";
  if (n < 1024) return `${n} B`;
  const units = ["KiB", "MiB", "GiB", "TiB"];
  let v = n / 1024;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) { v /= 1024; i += 1; }
  return `${v.toFixed(v >= 100 ? 0 : 1)} ${units[i]}`;
}
function fmtWhen(iso: string | null): string {
  if (!iso) return "—";
  const d = new Date(iso);
  return Number.isNaN(d.getTime()) ? iso : d.toLocaleString();
}
function shortSha(sha: string | null): string {
  return sha ? sha.slice(0, 10) : "—";
}

/* ---------- safe error copy / unavailable detection ---------- */

function isUnavailable(code?: string): boolean {
  const c = (code ?? "").toUpperCase();
  return (
    c.includes("UNAVAILABLE") ||
    c.includes("NOT_IMPLEMENTED") ||
    c.includes("METHOD_NOT_FOUND") ||
    c.includes("UNKNOWN_METHOD") ||
    c.includes("UNSUPPORTED") ||
    c === "NOT_FOUND_METHOD" ||
    c === "ENGINE_UNAVAILABLE"
  );
}
function safeGitError(code?: string): string {
  const c = (code ?? "").toUpperCase();
  if (isUnavailable(c))
    return "The Git module is unavailable. It needs MOLECULE_GIT_DIR configured and a system git binary on the engine host; the rest of Molecule is unaffected.";
  if (c.includes("MAINTENANCE"))
    return "Refused during maintenance/update. Git writes never race a migration or promotion; retry after the update completes."
  if (c.includes("PERMISSION") || c.includes("FORBIDDEN"))
    return "Permission denied by the engine. Git access needs git:read (browse), git:write (push unprotected branches), or git:admin (repo lifecycle and protection).";
  if (c.includes("NOT_FOUND"))
    return "Not found. The repository, ref, or path does not exist, or you do not have access to it.";
  if (c.includes("CONFLICT"))
    return "That conflicts with the current state (for example a duplicate slug, an archived repository, or a protected branch); reload and try again.";
  if (c.includes("VALIDATION") || c.includes("INVALID"))
    return "The engine rejected the values; check the slug, ref, and path and try again.";
  if (c.includes("QUOTA") || c.includes("TOO_LARGE") || c.includes("SIZE"))
    return "Refused by a size or quota cap (per-repo 1 GiB, total 10 GiB, blob 25 MiB, push pack 100 MiB).";
  return "The engine could not complete the request.";
}

interface LoadError { code?: string; message: string }

function UnavailableBanner({ onRetry }: { onRetry?: () => void }) {
  return (
    <div role="alert" style={bannerStyle("warning")}>
      <strong>Git module unavailable.</strong> No repository data was
      loaded — this is not an empty list. The module needs{" "}
      <span className="mono">MOLECULE_GIT_DIR</span> configured and a
      system <span className="mono">git</span> binary on the engine
      host (plan #78 §3). The rest of Molecule is unaffected.
      {onRetry ? (
        <> <Button onClick={onRetry}>Retry</Button></>
      ) : null}
    </div>
  );
}

function bannerStyle(tone: "warning" | "danger" | "info"): React.CSSProperties {
  return {
    border: "1px solid var(--surface-border)",
    borderLeft: `4px solid var(--${tone === "info" ? "accent" : tone})`,
    background: "var(--surface)",
    color: "var(--ink)",
    padding: "var(--space-3)",
    borderRadius: "var(--radius-md, 8px)",
    marginBottom: "var(--space-3)",
  };
}

const rowStyle: React.CSSProperties = {
  display: "flex", gap: "var(--space-2)", alignItems: "center",
  flexWrap: "wrap", padding: "6px 0",
};
const preStyle: React.CSSProperties = {
  overflowX: "auto", whiteSpace: "pre", fontSize: "var(--font-size-sm)",
  background: "var(--surface-muted, var(--surface))",
  border: "1px solid var(--surface-border)", borderRadius: "var(--radius-md, 8px)",
  padding: "var(--space-3)", maxHeight: "70vh", overflowY: "auto",
};

function stateTone(state: string | null): BadgeTone {
  switch ((state ?? "").toLowerCase()) {
    case "active": case "completed": case "mirrored": return "ok";
    case "archived": case "rejected": return "muted";
    case "ambiguous": case "diverged": case "degraded": case "quarantined": return "warning";
    case "failed": return "danger";
    default: return "info";
  }
}

function repoState(r: AnyObj): string {
  return str(r, "state", "status") ?? "unknown";
}
function authorField(c: AnyObj, field: "name" | "email" | "date"): string | null {
  const a = c.author;
  if (a && typeof a === "object") return str(a, field);
  if (field === "name") return str(c, "authorName", "author_name", "author");
  if (field === "email") return str(c, "authorEmail", "author_email");
  return str(c, "authoredAt", "authored_at", "date", "committedAt", "committed_at");
}

function repoName(r: AnyObj): string {
  return str(r, "displayName", "display_name", "name") ?? str(r, "slug") ?? "—";
}

/** Diverged/degraded consumer-pin badges, only when the engine
 *  actually reports pin state (S3); absence renders nothing. */
function PinBadges({ repo }: { repo: AnyObj }) {
  const pins = arr(repo, "consumerPins", "consumer_pins", "pins");
  const states = new Set<string>();
  const direct = str(repo, "pinState", "pin_state", "consumerState", "consumer_state");
  if (direct) states.add(direct.toLowerCase());
  for (const p of pins) {
    const s = str(p, "state", "status");
    if (s) states.add(s.toLowerCase());
  }
  return (
    <>
      {states.has("diverged") ? <Badge tone="warning">diverged</Badge> : null}
      {states.has("degraded") ? <Badge tone="danger">degraded</Badge> : null}
      {states.has("mirrored") && !states.has("diverged") && !states.has("degraded")
        ? <Badge tone="ok">mirrored</Badge> : null}
    </>
  );
}

export function GitPage({ slug }: { slug?: string }) {
  if (!hasPermission("git:read")) {
    return (
      <div>
        <PageHeader title="Git" description="Versioned storage for Molecule artefacts." />
        <EmptyState
          title="No Git access"
          description="Your role has no git:read permission, so repositories are not shown. Approver intentionally has no Git access; an Admin can grant git:read to a role explicitly."
        />
      </div>
    );
  }
  return slug ? <GitRepoDetail slug={slug} /> : <GitRepoList />;
}

/* ================= repo list ================= */

function GitRepoList() {
  const toast = useToast();
  const canAdmin = hasPermission("git:admin");
  const [repos, setRepos] = useState<AnyObj[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<LoadError | null>(null);
  const [cursor, setCursor] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [busy, setBusy] = useState(false);
  const [deleteTarget, setDeleteTarget] = useState<AnyObj | null>(null);
  const seq = useRef(0);

  // Create form
  const [newSlug, setNewSlug] = useState("");
  const [newName, setNewName] = useState("");
  const [newDesc, setNewDesc] = useState("");
  const [newBranch, setNewBranch] = useState("main");
  const slugError = newSlug && !SLUG_RE.test(newSlug)
    ? "Slug must match ^[a-z0-9][a-z0-9._-]{1,63}$ (lowercase, 2–64 chars)."
    : undefined;

  const load = useCallback(async (appendCursor?: string) => {
    const ticket = ++seq.current;
    if (!appendCursor) setLoading(true);
    const res = await getApi().listGitRepos(
      appendCursor ? { cursor: appendCursor, limit: 100 } : { limit: 100 },
    );
    if (ticket !== seq.current) return;
    setLoading(false);
    if (!res.ok || res.data == null) {
      // null data = design-preview / no bridge: unavailable, not empty.
      setError(res.ok
        ? { code: "UNAVAILABLE", message: safeGitError("UNAVAILABLE") }
        : { code: res.error.code, message: safeGitError(res.error.code) });
      return;
    }
    if (res.data.available === false) {
      // Engine reports DB rows but broker unavailable: banner, no list
      // presented as live (plan §11). Head/size would be unknown.
      setError({ code: "UNAVAILABLE", message: safeGitError("UNAVAILABLE") });
      return;
    }
    setError(null);
    const items = arr(res.data, "items", "repos", "repositories");
    setRepos((prev) => (appendCursor ? [...prev, ...items] : items));
    setCursor(nextCursor(res.data));
  }, []);
  useEffect(() => { void load(); }, [load]);

  const act = async (fn: () => Promise<any>, okMsg: string): Promise<boolean> => {
    if (busy) return false;
    setBusy(true);
    try {
      const res = await fn();
      if (!res.ok) { toast.error(safeGitError(res.error.code)); return false; }
      toast.success(okMsg);
      await load();
      return true;
    } finally { setBusy(false); }
  };

  const create = async () => {
    if (!SLUG_RE.test(newSlug)) { toast.error("Enter a valid slug first."); return; }
    const ok = await act(
      () => getApi().createGitRepo({
        slug: newSlug.trim(),
        displayName: newName.trim() || newSlug.trim(),
        description: newDesc.trim() || undefined,
        defaultBranch: newBranch.trim() || "main",
      }),
      `Repository ${newSlug.trim()} created (default branch protected)`,
    );
    if (ok) { setNewSlug(""); setNewName(""); setNewDesc(""); setNewBranch("main"); }
  };

  const q = query.trim().toLowerCase();
  const visible = q
    ? repos.filter((r) =>
        [str(r, "slug"), repoName(r), str(r, "description")]
          .some((v) => v?.toLowerCase().includes(q)))
    : repos;

  return (
    <div>
      <PageHeader
        title="Git"
        description="Lightweight, Molecule-owned repositories for workflows, Scripts, templates, checks, change sets, and config backups. Operators push feature branches; the protected default branch is Admin/system only."
        actions={<Button onClick={() => void load()} disabled={loading}>Reload</Button>}
      />
      {loading && repos.length === 0 ? (
        <LoadingState label="Loading repositories" />
      ) : error && isUnavailable(error.code) ? (
        <UnavailableBanner onRetry={() => void load()} />
      ) : error ? (
        <ErrorState title="Repositories unavailable" description={error.message}
          onRetry={() => void load()} />
      ) : (
        <>
          <Card title="Repositories">
            <TextField id="git-search" label="Search by name, slug, or description"
              value={query} onChange={(e) => setQuery(e.target.value)}
              placeholder="Search repositories" autoComplete="off" />
            {visible.length === 0 ? (
              <EmptyState
                title={repos.length === 0 ? "No repositories yet" : "No matches"}
                description={repos.length === 0
                  ? canAdmin
                    ? "Create the first repository below. It starts empty (no commits) with its default branch protected."
                    : "No repositories exist yet. Creating one requires git:admin."
                  : "No repository name, slug, or description matches that search."}
              />
            ) : (
              <div className="table-scroll">
                <table className="data-table">
                  <thead>
                    <tr>
                      <th scope="col">Repository</th><th scope="col">State</th>
                      <th scope="col">Default branch</th><th scope="col">Size</th>
                      <th scope="col">Last push</th><th scope="col">Actions</th>
                    </tr>
                  </thead>
                  <tbody>
                    {visible.map((r) => {
                      const rSlug = str(r, "slug") ?? "";
                      const state = repoState(r);
                      return (
                        <tr key={str(r, "id") ?? rSlug}>
                          <td>
                            <button type="button" className="link-button"
                              onClick={() => navigate(`/app/git/${encodeURIComponent(rSlug)}`)}>
                              <strong>{repoName(r)}</strong>
                            </button>{" "}
                            <span className="mono">{rSlug}</span> <PinBadges repo={r} />
                            {str(r, "description") ? <div>{str(r, "description")}</div> : null}
                            {bool(r, "needsOperator", "needs_operator") ? (
                              <div><Badge tone="warning">needs operator — ambiguous push operation</Badge></div>
                            ) : null}
                          </td>
                          <td><Badge tone={stateTone(state)}>{state}</Badge></td>
                          <td className="mono">{str(r, "defaultBranch", "default_branch") ?? "—"}</td>
                          <td>{fmtBytes(num(r, "sizeBytes", "size_bytes"))}</td>
                          <td>{fmtWhen(str(r, "lastPushAt", "last_push_at", "updatedAt", "updated_at"))}</td>
                          <td>
                            <div style={rowStyle}>
                              <Button onClick={() => navigate(`/app/git/${encodeURIComponent(rSlug)}`)}>
                                Open
                              </Button>
                              {canAdmin && state === "active" ? (
                                <Button disabled={busy} onClick={() => void act(
                                  () => getApi().archiveGitRepo({ slug: rSlug }),
                                  `Repository ${rSlug} archived (read-only)`)}>Archive</Button>
                              ) : null}
                              {canAdmin && state === "archived" ? (
                                <Button disabled={busy} onClick={() => void act(
                                  () => getApi().unarchiveGitRepo({ slug: rSlug }),
                                  `Repository ${rSlug} unarchived`)}>Unarchive</Button>
                              ) : null}
                              {canAdmin ? (
                                <Button variant="danger" disabled={busy}
                                  onClick={() => setDeleteTarget(r)}>Delete</Button>
                              ) : null}
                            </div>
                          </td>
                        </tr>
                      );
                    })}
                  </tbody>
                </table>
              </div>
            )}
            {cursor ? (
              <Button disabled={busy} onClick={() => void load(cursor)}>Load more</Button>
            ) : null}
          </Card>

          {canAdmin ? (
            <Card title="Create repository">
              <TextField id="git-new-slug" label="Slug" value={newSlug}
                onChange={(e) => setNewSlug(e.target.value)} error={slugError}
                hint="Unique, lowercase; the slug is an identifier, never a filesystem path."
                autoComplete="off" />
              <TextField id="git-new-name" label="Display name" value={newName}
                onChange={(e) => setNewName(e.target.value)} autoComplete="off" />
              <Textarea id="git-new-desc" label="Description" value={newDesc}
                onChange={(e) => setNewDesc(e.target.value)} rows={2} />
              <TextField id="git-new-branch" label="Default branch" value={newBranch}
                onChange={(e) => setNewBranch(e.target.value)}
                hint="Protected at creation: no force-push, no delete, no direct Operator push."
                autoComplete="off" />
              <Button variant="primary" disabled={busy || !newSlug || Boolean(slugError)}
                onClick={() => void create()}>Create repository</Button>
            </Card>
          ) : (
            <p role="note">Creating, archiving, and deleting repositories requires git:admin.</p>
          )}
          {canAdmin ? <BackupTab onChanged={() => void load()} /> : null}
        </>
      )}
      <ConfirmDialog
        open={deleteTarget !== null}
        title={`Delete repository ${str(deleteTarget, "slug") ?? ""}?`}
        description={
          <>The repository moves to quarantine first and is purged after the
          retention period (30 days by default). Clone/fetch/push stop
          immediately. This cannot be undone from the GUI once purged.</>
        }
        confirmLabel="Delete repository"
        requireTypedText={str(deleteTarget, "slug") ?? undefined}
        typedTextLabel={`Type the slug “${str(deleteTarget, "slug") ?? ""}” to confirm`}
        loading={busy}
        onCancel={() => setDeleteTarget(null)}
        onConfirm={() => {
          const rSlug = str(deleteTarget, "slug") ?? "";
          void act(
            () => getApi().deleteGitRepo({ slug: rSlug, confirmSlug: rSlug }),
            `Repository ${rSlug} deleted (quarantined)`,
          ).then((ok) => { if (ok) setDeleteTarget(null); });
        }}
      />
    </div>
  );
}

/* ================= repo detail ================= */

type TabId = "files" | "commits" | "diff" | "refs" | "push" | "protection" | "consumers" | "backup" | "clone";

function GitRepoDetail({ slug }: { slug: string }) {
  const toast = useToast();
  const canAdmin = hasPermission("git:admin");
  const [repo, setRepo] = useState<AnyObj | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<LoadError | null>(null);
  const [tab, setTab] = useState<TabId>("files");
  const [refName, setRefName] = useState("");
  const [busy, setBusy] = useState(false);
  const [deleteOpen, setDeleteOpen] = useState(false);

  const load = useCallback(async () => {
    setLoading(true);
    const res = await getApi().getGitRepo({ slug });
    setLoading(false);
    if (!res.ok || res.data == null) {
      setError(res.ok
        ? { code: "UNAVAILABLE", message: safeGitError("UNAVAILABLE") }
        : { code: res.error.code, message: safeGitError(res.error.code) });
      return;
    }
    setError(null);
    const r: AnyObj = (res.data.repo ?? res.data) as AnyObj;
    setRepo(r);
    setRefName((prev) => prev || str(r, "defaultBranch", "default_branch") || "main");
  }, [slug]);
  useEffect(() => { void load(); }, [load]);

  const act = async (fn: () => Promise<any>, okMsg: string): Promise<boolean> => {
    if (busy) return false;
    setBusy(true);
    try {
      const res = await fn();
      if (!res.ok) { toast.error(safeGitError(res.error.code)); return false; }
      toast.success(okMsg);
      await load();
      return true;
    } finally { setBusy(false); }
  };

  if (loading && !repo) return <LoadingState label={`Loading repository ${slug}`} />;
  if (error && isUnavailable(error.code)) {
    return (
      <div>
        <PageHeader title={`Git · ${slug}`} />
        <UnavailableBanner onRetry={() => void load()} />
        <Button onClick={() => navigate("/app/git")}>Back to repositories</Button>
      </div>
    );
  }
  if (error || !repo) {
    return (
      <div>
        <PageHeader title={`Git · ${slug}`} />
        <ErrorState title="Repository unavailable"
          description={error?.message ?? "The engine returned no repository."}
          onRetry={() => void load()} />
        <Button onClick={() => navigate("/app/git")}>Back to repositories</Button>
      </div>
    );
  }

  const state = repoState(repo);
  const head = str(repo, "headSha", "head_sha")
    ?? (repo.head && typeof repo.head === "object" ? str(repo.head, "sha") : str(repo, "head"));
  const empty = bool(repo, "empty", "isEmpty") ?? (head === null);
  const pins = arr(repo, "consumerPins", "consumer_pins", "pins");

  return (
    <div>
      <PageHeader
        title={repoName(repo)}
        description={str(repo, "description") ?? undefined}
        actions={
          <div style={rowStyle}>
            <Button onClick={() => navigate("/app/git")}>All repositories</Button>
            <Button onClick={() => void load()}>Reload</Button>
            {canAdmin && state === "active" ? (
              <Button disabled={busy} onClick={() => void act(
                () => getApi().archiveGitRepo({ slug }), "Archived (read-only)")}>
                Archive</Button>
            ) : null}
            {canAdmin && state === "archived" ? (
              <Button disabled={busy} onClick={() => void act(
                () => getApi().unarchiveGitRepo({ slug }), "Unarchived")}>
                Unarchive</Button>
            ) : null}
            {canAdmin ? (
              <Button variant="danger" disabled={busy} onClick={() => setDeleteOpen(true)}>
                Delete</Button>
            ) : null}
          </div>
        }
      />
      <div style={rowStyle} aria-label="Repository summary">
        <span className="mono">{slug}</span>
        <Badge tone={stateTone(state)}>{state}</Badge>
        <PinBadges repo={repo} />
        <span>Default branch: <span className="mono">
          {str(repo, "defaultBranch", "default_branch") ?? "—"}</span></span>
        <span>Head: <span className="mono">{empty ? "no commits yet" : shortSha(head)}</span></span>
        <span>Size: {fmtBytes(num(repo, "sizeBytes", "size_bytes"))}</span>
        <span>Owner: {str(repo, "ownerKind", "owner_kind") ?? "—"}
          {str(repo, "ownerRef", "owner_ref") ? ` (${str(repo, "ownerRef", "owner_ref")})` : ""}</span>
        <span>Created: {fmtWhen(str(repo, "createdAt", "created_at"))}
          {str(repo, "createdBy", "created_by") ? ` by ${str(repo, "createdBy", "created_by")}` : ""}</span>
      </div>

      {state === "archived" ? (
        <div role="status" style={bannerStyle("info")}>
          <strong>Archived — read-only.</strong> Browsing and clone/fetch
          still work; pushes and consumer commits are refused until an
          Admin unarchives this repository.
        </div>
      ) : null}
      {bool(repo, "needsOperator", "needs_operator") ? (
        <div role="alert" style={bannerStyle("danger")}>
          <strong>Needs operator:</strong> a push operation is ambiguous
          (crash or disconnect mid-push). Pushes to this repository are
          refused until an Admin resolves it; see Push operations. Nothing
          was silently applied or discarded.
        </div>
      ) : null}
      {pins.length > 0 ? (
        <Card title="Consumer pins">
          {pins.map((p, i) => (
            <div key={i} style={rowStyle}>
              <strong>{str(p, "consumerKind", "consumer_kind") ?? "consumer"}</strong>
              <span className="mono">{str(p, "consumerId", "consumer_id") ?? "—"}</span>
              <span>pinned at <span className="mono">
                {shortSha(str(p, "pinnedCommit", "pinned_commit"))}</span></span>
              {str(p, "sourceVersion", "source_version")
                ? <span>source version {str(p, "sourceVersion", "source_version")}</span> : null}
              <Badge tone={stateTone(str(p, "state", "status"))}>
                {str(p, "state", "status") ?? "unknown"}</Badge>
            </div>
          ))}
          <p>DB remains truth for published versions; a diverged pin means
            the repo moved beyond the pinned commit and nothing was
            auto-published.</p>
        </Card>
      ) : null}

      <div style={rowStyle}>
        <TextField id="git-ref" label="Ref (branch, tag, or commit SHA)"
          value={refName} onChange={(e) => setRefName(e.target.value)}
          autoComplete="off" />
      </div>
      <Tabs
        ariaLabel="Repository sections"
        active={tab}
        onChange={(id) => setTab(id as TabId)}
        tabs={[
          { id: "files", label: "Files" },
          { id: "commits", label: "Commits" },
          { id: "diff", label: "Diff" },
          { id: "refs", label: "Refs" },
          { id: "push", label: "Push operations" },
          { id: "protection", label: "Protection" },
          { id: "consumers", label: "Consumers" },
          { id: "backup", label: "Backup" },
          { id: "clone", label: "Clone" },
        ]}
      />
      {tab === "files" ? <FilesTab slug={slug} refName={refName} empty={empty} /> : null}
      {tab === "commits" ? <CommitsTab slug={slug} refName={refName} empty={empty} /> : null}
      {tab === "diff" ? <DiffTab slug={slug} defaultRef={refName} /> : null}
      {tab === "refs" ? <RefsTab slug={slug} onPickRef={(r) => { setRefName(r); setTab("files"); }} /> : null}
      {tab === "push" ? <PushOpsTab slug={slug} /> : null}
      {tab === "protection" ? (
        <ProtectionTab slug={slug} repo={repo} canAdmin={canAdmin}
          onRepoChanged={() => void load()} />
      ) : null}
      {tab === "consumers" ? <ConsumersTab slug={slug} /> : null}
      {tab === "backup" ? <BackupTab slug={slug} onChanged={() => void load()} /> : null}
      {tab === "clone" ? <CloneTab slug={slug} /> : null}

      <ConfirmDialog
        open={deleteOpen}
        title={`Delete repository ${slug}?`}
        description={
          <>The repository moves to quarantine first and is purged after the
          retention period (30 days by default). Clone/fetch/push stop
          immediately.</>
        }
        confirmLabel="Delete repository"
        requireTypedText={slug}
        typedTextLabel={`Type the slug “${slug}” to confirm`}
        loading={busy}
        onCancel={() => setDeleteOpen(false)}
        onConfirm={() => {
          void act(
            () => getApi().deleteGitRepo({ slug, confirmSlug: slug }),
            `Repository ${slug} deleted (quarantined)`,
          ).then((ok) => { if (ok) navigate("/app/git"); });
        }}
      />
    </div>
  );
}

/* ---------- shared tab load state ---------- */

function useTabLoad<T>(loader: () => Promise<{ data?: T; error?: LoadError }>, deps: unknown[]) {
  const [data, setData] = useState<T | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<LoadError | null>(null);
  const seq = useRef(0);
  const reload = useCallback(async () => {
    const ticket = ++seq.current;
    setLoading(true);
    const out = await loader();
    if (ticket !== seq.current) return;
    setLoading(false);
    if (out.error) { setError(out.error); return; }
    setError(null);
    setData(out.data ?? null);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, deps);
  useEffect(() => { void reload(); }, [reload]);
  return { data, loading, error, reload, setData };
}

async function rpc(fn: () => Promise<any>): Promise<{ data?: any; error?: LoadError }> {
  const res = await fn();
  if (!res.ok) return { error: { code: res.error.code, message: safeGitError(res.error.code) } };
  if (res.data == null) return { error: { code: "UNAVAILABLE", message: safeGitError("UNAVAILABLE") } };
  return { data: res.data };
}

function TabError({ error, onRetry, what }: { error: LoadError; onRetry: () => void; what: string }) {
  if (isUnavailable(error.code)) return <UnavailableBanner onRetry={onRetry} />;
  return <ErrorState title={`${what} unavailable`} description={error.message} onRetry={onRetry} />;
}

/* ---------- Files: tree + file view ---------- */

function FilesTab({ slug, refName, empty }: { slug: string; refName: string; empty: boolean }) {
  const [path, setPath] = useState("");
  const [filePath, setFilePath] = useState<string | null>(null);
  const tree = useTabLoad(
    () => rpc(() => getApi().listGitTree({ slug, ref: refName, path, limit: 1000 })),
    [slug, refName, path],
  );
  const file = useTabLoad(
    () => filePath
      ? rpc(() => getApi().getGitFile({ slug, ref: refName, path: filePath }))
      : Promise.resolve({ data: null }),
    [slug, refName, filePath],
  );

  if (empty) {
    return (
      <Card title="Files">
        <EmptyState title="No commits yet"
          description="This repository is empty. Content arrives via a consumer commit (workflow/Script/template/check export) or, once HTTP transport is enabled in S2, a git push to a feature branch." />
      </Card>
    );
  }
  const entries = arr(tree.data, "items", "entries", "tree", "files");
  const truncated = bool(tree.data, "truncated") === true;
  const crumbs = path ? path.split("/") : [];
  const f: AnyObj | null = file.data ? ((file.data.file ?? file.data) as AnyObj) : null;
  const isBinary = f ? (bool(f, "binary", "isBinary", "is_binary") ?? false) : false;
  const content = f ? str(f, "content", "text", "body") : null;

  return (
    <Card title="Files">
      <nav aria-label="Path" style={rowStyle}>
        <button type="button" className="link-button"
          onClick={() => { setPath(""); setFilePath(null); }}>
          {slug} @ {refName || "—"}
        </button>
        {crumbs.map((c, i) => (
          <span key={i}>
            {" / "}
            <button type="button" className="link-button"
              onClick={() => { setPath(crumbs.slice(0, i + 1).join("/")); setFilePath(null); }}>
              {c}
            </button>
          </span>
        ))}
      </nav>
      {tree.loading && !tree.data ? <LoadingState label="Loading file tree" />
        : tree.error ? <TabError error={tree.error} what="File tree" onRetry={() => void tree.reload()} />
        : entries.length === 0 ? (
          <EmptyState title="Empty directory"
            description={`No entries at ${path || "the repository root"} on ${refName}.`} />
        ) : (
          <>
            {truncated ? (
              <p role="status">Listing truncated at the page cap (1,000 entries); narrow the path to see the rest.</p>
            ) : null}
            <div className="table-scroll">
              <table className="data-table">
                <thead><tr>
                  <th scope="col">Name</th><th scope="col">Type</th>
                  <th scope="col">Size</th><th scope="col">Object</th>
                </tr></thead>
                <tbody>
                  {entries.map((e, i) => {
                    const name = str(e, "name") ?? str(e, "path") ?? "—";
                    const ePath = str(e, "path") ?? (path ? `${path}/${name}` : name);
                    const kind = (str(e, "type", "kind") ?? "").toLowerCase();
                    const isDir = kind === "tree" || kind === "dir" || kind === "directory";
                    return (
                      <tr key={`${ePath}-${i}`}>
                        <td>
                          <button type="button" className="link-button"
                            onClick={() => isDir
                              ? (setPath(ePath), setFilePath(null))
                              : setFilePath(ePath)}>
                            {name}{isDir ? "/" : ""}
                          </button>
                        </td>
                        <td>{isDir ? "directory" : kind || "file"}</td>
                        <td>{isDir ? "—" : fmtBytes(num(e, "sizeBytes", "size_bytes", "size"))}</td>
                        <td className="mono">{shortSha(str(e, "sha", "oid", "id"))}</td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          </>
        )}

      {filePath ? (
        <section aria-label={`File ${filePath}`}>
          <h3 className="mono">{filePath}</h3>
          {file.loading ? <LoadingState label="Loading file" />
            : file.error ? <TabError error={file.error} what="File" onRetry={() => void file.reload()} />
            : !f ? null
            : isBinary ? (
              <EmptyState title="Binary file"
                description={`Binary content is not rendered inline (${fmtBytes(num(f, "sizeBytes", "size_bytes", "size"))}). Clone or read it at a pinned commit via git.read.`} />
            ) : content === null ? (
              <EmptyState title="Content not shown"
                description="The engine returned metadata only (the inline view cap is 1 MiB). The file exists; its content was not loaded." />
            ) : (
              <>
                <div style={rowStyle}>
                  <span>{fmtBytes(num(f, "sizeBytes", "size_bytes", "size"))}</span>
                  <span className="mono">{shortSha(str(f, "sha", "oid"))}</span>
                  {bool(f, "truncated") ? <Badge tone="warning">truncated at 1 MiB</Badge> : null}
                </div>
                <pre style={preStyle} tabIndex={0}>{content}</pre>
              </>
            )}
        </section>
      ) : null}
    </Card>
  );
}

/* ---------- Commits + commit detail ---------- */

function CommitsTab({ slug, refName, empty }: { slug: string; refName: string; empty: boolean }) {
  const [commits, setCommits] = useState<AnyObj[]>([]);
  const [cursor, setCursor] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<LoadError | null>(null);
  const [selectedSha, setSelectedSha] = useState<string | null>(null);
  const seq = useRef(0);

  const load = useCallback(async (appendCursor?: string) => {
    const ticket = ++seq.current;
    if (!appendCursor) setLoading(true);
    const out = await rpc(() => getApi().listGitCommits({
      slug, ref: refName, limit: 100,
      ...(appendCursor ? { cursor: appendCursor } : {}),
    }));
    if (ticket !== seq.current) return;
    setLoading(false);
    if (out.error) { setError(out.error); return; }
    setError(null);
    const items = arr(out.data, "items", "commits");
    setCommits((prev) => (appendCursor ? [...prev, ...items] : items));
    setCursor(nextCursor(out.data));
  }, [slug, refName]);
  useEffect(() => { void load(); }, [load]);

  if (empty) {
    return (
      <Card title="Commits">
        <EmptyState title="No commits yet"
          description="This repository has no history. The first consumer commit or push will appear here." />
      </Card>
    );
  }
  return (
    <Card title={`Commits on ${refName || "—"}`}>
      {loading && commits.length === 0 ? <LoadingState label="Loading commits" />
        : error ? <TabError error={error} what="Commits" onRetry={() => void load()} />
        : commits.length === 0 ? (
          <EmptyState title="No commits"
            description={`No commits are reachable from ${refName}. Check the ref name.`} />
        ) : (
          <>
            <div className="table-scroll">
              <table className="data-table">
                <thead><tr>
                  <th scope="col">Commit</th><th scope="col">Subject</th>
                  <th scope="col">Author</th><th scope="col">When</th>
                </tr></thead>
                <tbody>
                  {commits.map((c, i) => {
                    const sha = str(c, "sha", "id", "oid") ?? "";
                    return (
                      <tr key={sha || i}>
                        <td>
                          <button type="button" className="link-button mono"
                            onClick={() => setSelectedSha(sha)}>{shortSha(sha)}</button>
                        </td>
                        <td>{str(c, "subject", "message", "summary") ?? "—"}</td>
                        <td>{authorField(c, "name") ?? "—"}</td>
                        <td>{fmtWhen(authorField(c, "date"))}</td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
            {cursor ? <Button onClick={() => void load(cursor)}>Load more</Button> : null}
          </>
        )}
      {selectedSha ? <CommitDetail slug={slug} sha={selectedSha} /> : null}
    </Card>
  );
}

function CommitDetail({ slug, sha }: { slug: string; sha: string }) {
  const detail = useTabLoad(
    () => rpc(() => getApi().getGitCommit({ slug, sha })), [slug, sha]);
  const c: AnyObj | null = detail.data ? ((detail.data.commit ?? detail.data) as AnyObj) : null;
  const parents = c ? arr(c, "parents", "parentShas", "parent_shas") : [];
  const parentStrs = parents.map((p) =>
    typeof p === "string" ? p : str(p as AnyObj, "sha", "id") ?? "").filter(Boolean);
  const parent = parentStrs[0] ?? null;
  const diff = useTabLoad(
    () => parent
      ? rpc(() => getApi().getGitDiff({ slug, from: parent, to: sha, base: parent, head: sha }))
      : Promise.resolve({ data: null }),
    [slug, sha, parent]);

  return (
    <section aria-label={`Commit ${sha}`}>
      <h3 className="mono">{sha}</h3>
      {detail.loading ? <LoadingState label="Loading commit" />
        : detail.error ? <TabError error={detail.error} what="Commit" onRetry={() => void detail.reload()} />
        : c ? (
          <>
            <p><strong>{str(c, "subject", "summary") ?? "—"}</strong></p>
            {str(c, "body", "message") && str(c, "body", "message") !== str(c, "subject", "summary")
              ? <pre style={preStyle}>{str(c, "body", "message")}</pre> : null}
            <div style={rowStyle}>
              <span>Author: {authorField(c, "name") ?? "—"}
                {authorField(c, "email") ? ` <${authorField(c, "email")}>` : ""}</span>
              <span>{fmtWhen(authorField(c, "date"))}</span>
              {parentStrs.length > 0
                ? <span>Parents: <span className="mono">{parentStrs.map(shortSha).join(", ")}</span></span>
                : <span>Root commit (no parents)</span>}
            </div>
          </>
        ) : null}
      <h4>Changes in this commit</h4>
      {!c ? null
        : !parent ? (
          <>
            <p>Root commit — no parent to diff against. Files introduced:</p>
            <DiffView data={{ files: arr(c, "files") }} />
          </>
        )
        : diff.loading ? <LoadingState label="Loading diff" />
        : diff.error ? <TabError error={diff.error} what="Diff" onRetry={() => void diff.reload()} />
        : <DiffView data={diff.data} />}
    </section>
  );
}

/* ---------- Diff (compare + shared renderer) ---------- */

function DiffView({ data }: { data: any }) {
  if (!data) return null;
  const files = arr(data, "files", "items", "changes");
  const unified = str(data, "diff", "patch", "unifiedDiff", "unified_diff");
  const truncated = bool(data, "truncated") === true;
  if (files.length === 0 && !unified) {
    return <EmptyState title="No differences"
      description="The compared refs have identical trees, or the diff is empty." />;
  }
  return (
    <div>
      {truncated ? (
        <p role="status">Diff truncated at the cap (200 files / 2 MiB). Counts below cover only what was returned.</p>
      ) : null}
      {files.map((f, i) => {
        const path = str(f, "path", "newPath", "new_path", "name") ?? `file ${i + 1}`;
        const oldPath = str(f, "oldPath", "old_path");
        const isBinary = bool(f, "binary", "isBinary", "is_binary") ?? false;
        const patch = str(f, "patch", "diff", "unifiedDiff", "unified_diff");
        const rawStatus = str(f, "status", "changeType", "change_type") ?? "modified";
        const statusLabel = ({ A: "added", M: "modified", D: "deleted", R: "renamed", C: "copied", T: "type-changed" } as Record<string, string>)[rawStatus] ?? rawStatus;
        const adds = num(f, "additions", "added", "insertions");
        const dels = num(f, "deletions", "deleted", "removals");
        return (
          <details key={`${path}-${i}`} open={files.length <= 5}>
            <summary>
              <span className="mono">{oldPath && oldPath !== path ? `${oldPath} → ${path}` : path}</span>
              {" "}<Badge tone="muted">{statusLabel}</Badge>
              {adds !== null || dels !== null
                ? <span> +{adds ?? 0} / −{dels ?? 0}</span> : null}
              {bool(f, "truncated") ? <> <Badge tone="warning">truncated</Badge></> : null}
            </summary>
            {isBinary ? (
              <p>Binary file — named here, not rendered.</p>
            ) : patch ? (
              <pre style={preStyle} tabIndex={0}>{patch}</pre>
            ) : unified ? (
              <p>Patch is in the unified diff below.</p>
            ) : (
              <p>Patch text was not returned for this file (cap or metadata-only response).</p>
            )}
          </details>
        );
      })}
      {unified ? (<><h4>Unified diff</h4><pre style={preStyle} tabIndex={0}>{unified}</pre></>) : null}
    </div>
  );
}

function DiffTab({ slug, defaultRef }: { slug: string; defaultRef: string }) {
  const [base, setBase] = useState("");
  const [head, setHead] = useState(defaultRef);
  const [submitted, setSubmitted] = useState<{ base: string; head: string } | null>(null);
  const diff = useTabLoad(
    () => submitted
      ? rpc(() => getApi().getGitDiff({ slug, base: submitted.base, head: submitted.head, from: submitted.base, to: submitted.head }))
      : Promise.resolve({ data: null }),
    [slug, submitted],
  );
  return (
    <Card title="Compare refs">
      <p>Unified diff between two refs (branch, tag, or commit SHA).
        Capped at 200 files / 2 MiB; truncation is flagged, never silent.</p>
      <TextField id="git-diff-base" label="Base ref" value={base}
        onChange={(e) => setBase(e.target.value)} autoComplete="off"
        placeholder="e.g. main" />
      <TextField id="git-diff-head" label="Head ref" value={head}
        onChange={(e) => setHead(e.target.value)} autoComplete="off" />
      <Button variant="primary" disabled={!base.trim() || !head.trim()}
        onClick={() => setSubmitted({ base: base.trim(), head: head.trim() })}>
        Show diff</Button>
      {!submitted ? (
        <EmptyState title="No comparison yet"
          description="Enter a base and head ref to see the diff between them." />
      ) : diff.loading ? <LoadingState label="Loading diff" />
        : diff.error ? <TabError error={diff.error} what="Diff" onRetry={() => void diff.reload()} />
        : <DiffView data={diff.data} />}
    </Card>
  );
}

/* ---------- Refs ---------- */

function RefsTab({ slug, onPickRef }: { slug: string; onPickRef: (ref: string) => void }) {
  const refs = useTabLoad(
    () => rpc(() => getApi().listGitRefs({ slug })), [slug]);
  const items = arr(refs.data, "items", "refs", "branches");
  const branches = items.filter((r) =>
    !/tag/i.test(str(r, "type", "kind") ?? "") &&
    !(str(r, "name", "refName", "ref_name") ?? "").startsWith("refs/tags/"));
  const tags = items.filter((r) => !branches.includes(r));

  const renderList = (title: string, list: AnyObj[]) => (
    <>
      <h3>{title}</h3>
      {list.length === 0
        ? <EmptyState title={`No ${title.toLowerCase()}`}
            description={`This repository has no ${title.toLowerCase()} yet.`} />
        : (
          <div className="table-scroll">
            <table className="data-table">
              <thead><tr>
                <th scope="col">Name</th><th scope="col">Commit</th><th scope="col">Actions</th>
              </tr></thead>
              <tbody>
                {list.map((r, i) => {
                  const full = str(r, "name", "refName", "ref_name") ?? "—";
                  const short = full.replace(/^refs\/(heads|tags)\//, "");
                  return (
                    <tr key={`${full}-${i}`}>
                      <td>
                        <span className="mono">{short}</span>{" "}
                        {bool(r, "isDefault", "is_default", "default")
                          ? <Badge tone="info">default</Badge> : null}
                        {bool(r, "protected") ? <Badge tone="warning">protected</Badge> : null}
                      </td>
                      <td className="mono">{shortSha(str(r, "sha", "oid", "target"))}</td>
                      <td><Button onClick={() => onPickRef(short)}>Browse</Button></td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
    </>
  );

  return (
    <Card title="Branches and tags">
      {refs.loading && !refs.data ? <LoadingState label="Loading refs" />
        : refs.error ? <TabError error={refs.error} what="Refs" onRetry={() => void refs.reload()} />
        : items.length === 0 ? (
          <EmptyState title="No refs yet"
            description="No branches or tags exist — the repository has no commits yet." />
        ) : (<>{renderList("Branches", branches)}{renderList("Tags", tags)}</>)}
    </Card>
  );
}

/* ---------- Push operations ---------- */

function PushOpsTab({ slug }: { slug: string }) {
  const [ops, setOps] = useState<AnyObj[]>([]);
  const [cursor, setCursor] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<LoadError | null>(null);
  const seq = useRef(0);

  const load = useCallback(async (appendCursor?: string) => {
    const ticket = ++seq.current;
    if (!appendCursor) setLoading(true);
    const out = await rpc(() => getApi().listGitPushOperations({
      slug, limit: 100, ...(appendCursor ? { cursor: appendCursor } : {}),
    }));
    if (ticket !== seq.current) return;
    setLoading(false);
    if (out.error) { setError(out.error); return; }
    setError(null);
    const items = arr(out.data, "items", "operations", "pushOperations", "push_operations");
    setOps((prev) => (appendCursor ? [...prev, ...items] : items));
    setCursor(nextCursor(out.data));
  }, [slug]);
  useEffect(() => { void load(); }, [load]);

  const ambiguous = ops.filter((o) =>
    (str(o, "state", "status") ?? "").toLowerCase() === "ambiguous");

  return (
    <Card title="Push operations"
      actions={<Button onClick={() => void load()}>Reload</Button>}>
      <p>Every push and consumer commit is an audited operation:
        received → quarantined → validated → refs moved → audited →
        completed, or rejected with a reason. A crash mid-push leaves the
        operation <strong>ambiguous</strong> for reconcile — never assumed
        applied, never assumed clean.</p>
      {ambiguous.length > 0 ? (
        <div role="alert" style={bannerStyle("danger")}>
          <strong>{ambiguous.length} ambiguous operation(s).</strong> Pushes
          to this repository are refused until an Admin resolves them
          (accept-as-is with an audit note, or restore refs to the recorded
          old SHAs). S1 exposes no resolve RPC in the GUI yet — resolution
          is an engine/Admin action, not a silent retry.
        </div>
      ) : null}
      {loading && ops.length === 0 ? <LoadingState label="Loading push operations" />
        : error ? <TabError error={error} what="Push operations" onRetry={() => void load()} />
        : ops.length === 0 ? (
          <EmptyState title="No push operations yet"
            description="No push or consumer commit has been recorded for this repository." />
        ) : (
          <>
            <div className="table-scroll">
              <table className="data-table">
                <thead><tr>
                  <th scope="col">Operation</th><th scope="col">State</th>
                  <th scope="col">Result</th><th scope="col">Actor / transport</th>
                  <th scope="col">Ref updates</th><th scope="col">When</th>
                </tr></thead>
                <tbody>
                  {ops.map((o, i) => {
                    const state = str(o, "state", "status") ?? "unknown";
                    const updates = arr(o, "refUpdates", "ref_updates", "updates");
                    return (
                      <tr key={str(o, "id") ?? i}>
                        <td className="mono">{shortSha(str(o, "id"))}</td>
                        <td><Badge tone={stateTone(state)}>{state}</Badge></td>
                        <td>
                          {str(o, "result") ?? "—"}
                          {str(o, "reason") ? <div>{str(o, "reason")}</div> : null}
                          {num(o, "packBytes", "pack_bytes") !== null
                            ? <div>{fmtBytes(num(o, "packBytes", "pack_bytes"))} pack</div> : null}
                        </td>
                        <td>{str(o, "actor") ?? "—"}
                          {str(o, "transport") ? ` / ${str(o, "transport")}` : ""}</td>
                        <td>
                          {updates.length === 0 ? "—" : updates.map((u, j) => (
                            <div key={j} className="mono">
                              {(str(u, "refName", "ref_name", "ref") ?? "—")
                                .replace(/^refs\/(heads|tags)\//, "")}
                              {": "}{shortSha(str(u, "oldSha", "old_sha"))}
                              {" → "}{shortSha(str(u, "newSha", "new_sha"))}
                              {bool(u, "forced") ? " (forced)" : ""}
                              {bool(u, "applied") === false ? " (not applied)" : ""}
                            </div>
                          ))}
                        </td>
                        <td>{fmtWhen(str(o, "createdAt", "created_at"))}</td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
            {cursor ? <Button onClick={() => void load(cursor)}>Load more</Button> : null}
          </>
        )}
    </Card>
  );
}

/* ---------- Protection + repo settings ---------- */

function ProtectionTab({ slug, repo, canAdmin, onRepoChanged }: {
  slug: string; repo: AnyObj; canAdmin: boolean; onRepoChanged: () => void;
}) {
  const toast = useToast();
  const rules = useTabLoad(
    () => rpc(() => getApi().listGitProtection({ slug })), [slug]);
  const [busy, setBusy] = useState(false);

  // Rule editor
  const [pattern, setPattern] = useState(str(repo, "defaultBranch", "default_branch") ?? "main");
  const [allowDirectPush, setAllowDirectPush] = useState("admin");
  const [allowForce, setAllowForce] = useState(false);
  const [allowDelete, setAllowDelete] = useState(false);

  // Repo settings (git.repo.update)
  const [displayName, setDisplayName] = useState(repoName(repo));
  const [description, setDescription] = useState(str(repo, "description") ?? "");
  const [defaultBranch, setDefaultBranch] = useState(
    str(repo, "defaultBranch", "default_branch") ?? "main");

  const items = arr(rules.data, "items", "rules", "protection", "protectedBranches");

  const saveRule = async () => {
    if (busy || !pattern.trim()) return;
    setBusy(true);
    const res = await getApi().setGitProtection({
      slug, pattern: pattern.trim(), allowDirectPush, allowForce, allowDelete,
    });
    setBusy(false);
    if (!res.ok) { toast.error(safeGitError(res.error.code)); return; }
    toast.success(`Protection for ${pattern.trim()} saved`);
    await rules.reload();
  };

  const saveSettings = async () => {
    if (busy) return;
    setBusy(true);
    const res = await getApi().updateGitRepo({
      slug,
      displayName: displayName.trim() || undefined,
      description: description.trim() || undefined,
      defaultBranch: defaultBranch.trim() || undefined,
    });
    setBusy(false);
    if (!res.ok) { toast.error(safeGitError(res.error.code)); return; }
    toast.success("Repository settings saved (slug and storage never move)");
    onRepoChanged();
  };

  return (
    <>
      <Card title="Branch protection">
        <div role="note" style={bannerStyle("info")}>
          <strong>Operator rule:</strong> an Operator (git:write) can push
          feature branches but can <strong>never direct-push the protected
          default branch</strong> — not even a fast-forward. Promotion is an
          Admin push or a consumer/Studio flow committing as the system
          actor. This is the Phase-1 substitute for pull-request review.
          Approver has no Git permission at all.
        </div>
        {rules.loading && !rules.data ? <LoadingState label="Loading protection rules" />
          : rules.error ? <TabError error={rules.error} what="Protection" onRetry={() => void rules.reload()} />
          : items.length === 0 ? (
            <EmptyState title="No protection rules reported"
              description="The engine returned no rules. The default branch is protected at creation, so treat this as unknown — not as unprotected — until the engine reports its rules." />
          ) : (
            <div className="table-scroll">
              <table className="data-table">
                <thead><tr>
                  <th scope="col">Pattern</th><th scope="col">Direct push</th>
                  <th scope="col">Force-push</th><th scope="col">Delete</th>
                  {canAdmin ? <th scope="col">Actions</th> : null}
                </tr></thead>
                <tbody>
                  {items.map((r, i) => (
                    <tr key={`${str(r, "pattern") ?? i}`}>
                      <td className="mono">{str(r, "pattern") ?? "—"}</td>
                      <td>{str(r, "allowDirectPush", "allow_direct_push") ?? "—"}</td>
                      <td>{bool(r, "allowForce", "allow_force") ? "allowed" : "refused"}</td>
                      <td>{bool(r, "allowDelete", "allow_delete") ? "allowed" : "refused"}</td>
                      {canAdmin ? (
                        <td><Button onClick={() => {
                          setPattern(str(r, "pattern") ?? "");
                          setAllowDirectPush(str(r, "allowDirectPush", "allow_direct_push") ?? "admin");
                          setAllowForce(bool(r, "allowForce", "allow_force") ?? false);
                          setAllowDelete(bool(r, "allowDelete", "allow_delete") ?? false);
                        }}>Edit</Button></td>
                      ) : null}
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}

        {canAdmin ? (
          <section aria-label="Edit protection rule">
            <h3>Add or update a rule</h3>
            <TextField id="git-prot-pattern" label="Branch pattern" value={pattern}
              onChange={(e) => setPattern(e.target.value)} autoComplete="off"
              hint="Exact branch name or pattern, e.g. main or release/*." />
            <Select id="git-prot-direct" label="Who may direct-push"
              value={allowDirectPush} onChange={(e) => setAllowDirectPush(e.target.value)}
              options={[
                { value: "admin", label: "Admin only (Operator never)" },
                { value: "none", label: "Nobody (system/consumer commits only)" },
              ]} />
            <div style={rowStyle}>
              <label>
                <input type="checkbox" checked={allowForce}
                  onChange={(e) => setAllowForce(e.target.checked)} /> Allow force-push
              </label>
              <label>
                <input type="checkbox" checked={allowDelete}
                  onChange={(e) => setAllowDelete(e.target.checked)} /> Allow delete
              </label>
            </div>
            <p>Force-push/delete on a protected branch stays Admin-only and
              audited with before/after SHAs; rewriting the default
              branch additionally needs typed confirmation.</p>
            <Button variant="primary" disabled={busy || !pattern.trim()}
              onClick={() => void saveRule()}>Save protection rule</Button>
          </section>
        ) : (
          <p role="note">Changing protection requires git:admin.</p>
        )}
      </Card>

      {canAdmin ? (
        <Card title="Repository settings">
          <TextField id="git-set-name" label="Display name" value={displayName}
            onChange={(e) => setDisplayName(e.target.value)} autoComplete="off" />
          <Textarea id="git-set-desc" label="Description" value={description}
            onChange={(e) => setDescription(e.target.value)} rows={2} />
          <TextField id="git-set-branch" label="Default branch" value={defaultBranch}
            onChange={(e) => setDefaultBranch(e.target.value)} autoComplete="off"
            hint="Must already exist. Renaming changes display metadata only — the slug and on-disk repo never move." />
          <Button variant="primary" disabled={busy} onClick={() => void saveSettings()}>
            Save settings</Button>
        </Card>
      ) : null}
    </>
  );
}

/* ---------- Consumers (S3: export / import-draft / pins) ---------- */

const CONSUMER_KINDS = [
  { value: "script", label: "Script" },
  { value: "check", label: "Check" },
  { value: "workflow", label: "Workflow" },
];

function ConsumersTab({ slug }: { slug: string }) {
  const toast = useToast();
  const canWrite = hasPermission("git:write") || hasPermission("git:admin");
  const pins = useTabLoad(
    () => rpc(() => getApi().listGitConsumerPins({ repo: slug })), [slug]);
  const items = arr(pins.data, "items", "pins");
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<string | null>(null);

  // Export form
  const [exportKind, setExportKind] = useState("script");
  const [exportId, setExportId] = useState("");
  const [exportRepo, setExportRepo] = useState(slug);
  const [exportVersion, setExportVersion] = useState("");

  // Import-draft form
  const [importKind, setImportKind] = useState("script");
  const [importId, setImportId] = useState("");
  const [importName, setImportName] = useState("");
  const [importRepo, setImportRepo] = useState(slug);
  const [importPath, setImportPath] = useState("");
  const [importSha, setImportSha] = useState("");
  const shaValid = /^[0-9a-f]{40}$/.test(importSha.trim());

  const doExport = async () => {
    if (busy || !exportId.trim() || !exportRepo.trim()) return;
    const version = exportVersion.trim() ? Number(exportVersion.trim()) : undefined;
    if (version !== undefined && (!Number.isInteger(version) || version <= 0)) {
      toast.error("Version must be a positive integer, or blank for the published version.");
      return;
    }
    setBusy(true);
    const res = await getApi().exportGitConsumer({
      consumerKind: exportKind,
      consumerId: exportId.trim(),
      repo: exportRepo.trim(),
      ...(version !== undefined ? { version } : {}),
    });
    setBusy(false);
    if (!res.ok) {
      toast.error(safeGitError(res.error.code));
      await pins.reload();
      return;
    }
    const d: AnyObj = (res.data ?? {}) as AnyObj;
    setResult(
      `Exported ${exportKind} ${str(d, "consumerId") ?? exportId.trim()} ` +
      `v${str(d, "sourceVersion", "version") ?? "?"} to ${str(d, "repo") ?? exportRepo.trim()} ` +
      `at ${shortSha(str(d, "pinnedCommit", "commit"))} (mirrored).`);
    toast.success("Consumer exported and pinned");
    await pins.reload();
  };

  const doImport = async () => {
    if (busy || !importRepo.trim() || !importPath.trim() || !shaValid) return;
    setBusy(true);
    const res = await getApi().importGitConsumerDraft({
      consumerKind: importKind,
      ...(importId.trim() ? { consumerId: importId.trim() } : {}),
      ...(importName.trim() ? { name: importName.trim() } : {}),
      repo: importRepo.trim(),
      path: importPath.trim(),
      commitSha: importSha.trim(),
    });
    setBusy(false);
    if (!res.ok) { toast.error(safeGitError(res.error.code)); return; }
    const d: AnyObj = (res.data ?? {}) as AnyObj;
    setResult(
      `Imported ${importKind} draft v${str(d, "version") ?? "?"} ` +
      `(${str(d, "slug") ?? str(d, "consumerId") ?? "new definition"}) from ` +
      `${shortSha(importSha.trim())} — draft only, nothing was published.`);
    toast.success("Draft imported (not published)");
    await pins.reload();
  };

  return (
    <>
      <Card title="Consumer pins">
        <p>DB remains truth for published Script, check, and workflow
          versions; git is the mirror. <strong>Mirrored</strong> means the
          repository head is the pinned commit, <strong>diverged</strong>
          means the repo moved beyond the pin (nothing was auto-published),
          and <strong>degraded</strong> means the last export failed.</p>
        {pins.loading && !pins.data ? <LoadingState label="Loading consumer pins" />
          : pins.error ? <TabError error={pins.error} what="Consumer pins" onRetry={() => void pins.reload()} />
          : items.length === 0 ? (
            <EmptyState title="No consumer pins for this repository"
              description="Export a published Script, check, or workflow below to create the first pin." />
          ) : (
            <div className="table-scroll">
              <table className="data-table">
                <thead><tr>
                  <th scope="col">Kind</th><th scope="col">Consumer</th>
                  <th scope="col">Source version</th><th scope="col">Pinned commit</th>
                  <th scope="col">Repo head</th><th scope="col">State</th>
                  <th scope="col">Updated</th>
                </tr></thead>
                <tbody>
                  {items.map((p, i) => (
                    <tr key={`${str(p, "consumerKind") ?? ""}-${str(p, "consumerId") ?? i}`}>
                      <td>{str(p, "consumerKind", "consumer_kind") ?? "—"}</td>
                      <td className="mono">{str(p, "consumerId", "consumer_id") ?? "—"}</td>
                      <td>{str(p, "sourceVersion", "source_version") ?? "—"}</td>
                      <td className="mono">{shortSha(str(p, "pinnedCommit", "pinned_commit"))}</td>
                      <td className="mono">
                        {bool(p, "headKnown") === false
                          ? "unknown"
                          : shortSha(str(p, "headSha", "head_sha"))}
                      </td>
                      <td>
                        <Badge tone={stateTone(str(p, "state", "status"))}>
                          {str(p, "state", "status") ?? "unknown"}
                        </Badge>
                      </td>
                      <td>{fmtWhen(str(p, "updatedAt", "updated_at"))}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        {result ? <p role="status">{result}</p> : null}
      </Card>

      <Card title="Export consumer to git">
        <p>Explicit action: serialises the published version (or the
          version you name) to <span className="mono">scripts/&lt;id&gt;/</span>,
          <span className="mono"> checks/&lt;id&gt;/</span>, or
          <span className="mono"> workflows/&lt;id&gt;/</span> and records the
          pin as mirrored. A failed export marks the pin degraded and never
          blocks publishing.</p>
        {canWrite ? (
          <>
            <Select id="git-consumer-export-kind" label="Consumer kind"
              value={exportKind} onChange={(e) => setExportKind(e.target.value)}
              options={CONSUMER_KINDS} />
            <TextField id="git-consumer-export-id" label="Consumer ID or slug"
              value={exportId} onChange={(e) => setExportId(e.target.value)}
              autoComplete="off" />
            <TextField id="git-consumer-export-repo" label="Repository"
              value={exportRepo} onChange={(e) => setExportRepo(e.target.value)}
              autoComplete="off" />
            <TextField id="git-consumer-export-version" label="Version (blank = published)"
              value={exportVersion} onChange={(e) => setExportVersion(e.target.value)}
              autoComplete="off" inputMode="numeric" />
            <Button variant="primary"
              disabled={busy || !exportId.trim() || !exportRepo.trim()}
              onClick={() => void doExport()}>Export and pin</Button>
          </>
        ) : (
          <p role="note">Exporting requires git:write or git:admin.</p>
        )}
      </Card>

      <Card title="Import draft from git">
        <p>Reads one file at a <strong>pinned full commit SHA</strong> —
          branch names are refused — and creates a <strong>draft version
          only</strong>. It never publishes and never overwrites a published
          version. Workflow import is unsupported (workflows have no draft
          lifecycle); the engine says so plainly.</p>
        {canWrite ? (
          <>
            <Select id="git-consumer-import-kind" label="Consumer kind"
              value={importKind} onChange={(e) => setImportKind(e.target.value)}
              options={CONSUMER_KINDS} />
            <TextField id="git-consumer-import-id"
              label="Consumer ID or slug (blank = new definition)"
              value={importId} onChange={(e) => setImportId(e.target.value)}
              autoComplete="off" />
            <TextField id="git-consumer-import-name"
              label="Name (required for a new definition)"
              value={importName} onChange={(e) => setImportName(e.target.value)}
              autoComplete="off" />
            <TextField id="git-consumer-import-repo" label="Repository"
              value={importRepo} onChange={(e) => setImportRepo(e.target.value)}
              autoComplete="off" />
            <TextField id="git-consumer-import-path" label="Path in repository"
              value={importPath} onChange={(e) => setImportPath(e.target.value)}
              autoComplete="off"
              hint="Export layout: scripts/<id>/source.py, checks/<id>/spec.json, workflows/<id>/definition.json." />
            <TextField id="git-consumer-import-sha" label="Pinned commit SHA (40 hex)"
              value={importSha} onChange={(e) => setImportSha(e.target.value)}
              autoComplete="off"
              hint={importSha.trim() && !shaValid
                ? "Must be a full 40-character lowercase hex commit SHA; branch names are refused."
                : undefined} />
            <Button variant="primary"
              disabled={busy || !importRepo.trim() || !importPath.trim() || !shaValid}
              onClick={() => void doImport()}>Import as draft</Button>
          </>
        ) : (
          <p role="note">Importing requires git:write or git:admin.</p>
        )}
      </Card>
    </>
  );
}

/* ---------- Clone panel (#34 T2 transport posture) ---------- */

function CloneTab({ slug }: { slug: string }) {
  const info = useTabLoad(
    () => rpc(() => getApi().getGitCloneInfo({ slug })), [slug]);
  const toast = useToast();
  const d: AnyObj | null = info.data ? ((info.data.cloneInfo ?? info.data) as AnyObj) : null;
  const enabled = d ? (bool(d, "transportEnabled") ?? false) : false;
  const clonePath = d ? str(d, "cloneUrl") : null;
  // cloneUrl is a path (/git/<slug>); the absolute URL is this
  // origin + that path, so it is correct behind a reverse proxy.
  const url = clonePath
    ? (/^https?:\/\//i.test(clonePath)
        ? clonePath
        : /^https?:\/\//i.test(window.location.origin)
          ? `${window.location.origin}${clonePath.startsWith("/") ? "" : "/"}${clonePath}`
          : clonePath)
    : null;
  const posture: AnyObj | null =
    d && d.posture && typeof d.posture === "object" ? (d.posture as AnyObj) : null;
  const ackExpiresAt = posture ? str(posture, "ackExpiresAt") : null;
  const ackLive = ackExpiresAt !== null && Date.parse(ackExpiresAt) > Date.now();
  const ackCidr = posture ? str(posture, "ackCidr") : null;
  const message = d ? str(d, "message") : null;
  const instructions = d ? str(d, "instructions") : null;
  const username = d ? str(d, "username") : null;

  const copy = async (text: string, what: string) => {
    try {
      await navigator.clipboard.writeText(text);
      toast.success(`${what} copied`);
    } catch {
      toast.error("Copy failed; select the text and copy it manually.");
    }
  };

  const ackWarning = ackLive ? (
    <div role="alert" style={bannerStyle("warning")}>
      <strong>Plaintext HTTP is acknowledged</strong> until{" "}
      {fmtWhen(ackExpiresAt)}
      {ackCidr ? (
        <> for source CIDR <span className="mono">{ackCidr}</span></>
      ) : (
        <> for any source address</>
      )}
      . A token sent over plain HTTP in this window can be sniffed by
      anyone on the segment — prefer loopback or an HTTPS origin.
    </div>
  ) : null;

  return (
    <Card title="Clone">
      {info.loading && !info.data ? <LoadingState label="Loading clone information" />
        : info.error && isUnavailable(info.error.code) ? (
          <>
            <UnavailableBanner onRetry={() => void info.reload()} />
            <p>Clone information could not be loaded, so no URL is shown —
              a guessed URL would be fake.</p>
          </>
        )
        : info.error ? <TabError error={info.error} what="Clone information" onRetry={() => void info.reload()} />
        : !enabled ? (
          <>
            <div role="status" style={bannerStyle("warning")}>
              <strong>Git HTTP transport is disabled.</strong>{" "}
              {message ??
                "Clone / fetch / push over smart HTTP are not available until an administrator enables the git surface in Settings > API Tokens."}
            </div>
            {ackWarning}
            {instructions ? <p>{instructions}</p> : null}
            <p>There is no session-cookie push and no anonymous access,
              ever. Browsing here and consumer commits are unaffected.</p>
          </>
        ) : (
          <>
            {ackWarning}
            {url ? (
              <>
                <p>Clone over Git smart HTTP. When git asks for credentials,
                  use {username ? (
                    <>username <span className="mono">{username}</span></>
                  ) : (
                    "your Molecule username"
                  )}{" "}
                  and an API token as the password — create one in
                  Settings &gt; API Tokens with the git scopes you need
                  (token scopes are a subset of your role; git:admin is
                  never token-grantable):</p>
                <pre style={preStyle} tabIndex={0}>{`git clone ${url}`}</pre>
                <div style={rowStyle}>
                  <Button onClick={() => void copy(`git clone ${url}`, "Clone command")}>
                    Copy clone command</Button>
                  <Button onClick={() => void copy(url, "Clone URL")}>
                    Copy URL</Button>
                </div>
              </>
            ) : (
              <EmptyState title="No clone URL reported"
                description="Transport reports enabled but the engine returned no URL, so none is shown." />
            )}
            {message ? <p>{message}</p> : null}
            {instructions ? <p>{instructions}</p> : null}
            <p>Push feature branches with git:write; the protected default
              branch refuses direct Operator pushes. Secrets, submodules,
              and Git LFS pointers are rejected on push.</p>
          </>
        )}
    </Card>
  );
}

/* ---------- Backup / restore / gc / quarantine (S4, §10) ---------- */

function BackupTab({ slug, onChanged }: { slug?: string; onChanged?: () => void }) {
  const toast = useToast();
  const canAdmin = hasPermission("git:admin");
  const backups = useTabLoad(
    () => canAdmin
      ? rpc(() => getApi().listGitBackups({ limit: 50 }))
      : Promise.resolve({ data: null }),
    [canAdmin],
  );
  const quarantine = useTabLoad(
    () => canAdmin
      ? rpc(() => getApi().listGitQuarantine({}))
      : Promise.resolve({ data: null }),
    [canAdmin],
  );
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<string | null>(null);
  const [restoreTarget, setRestoreTarget] = useState<AnyObj | null>(null);
  const [forceRestore, setForceRestore] = useState(false);
  const [purgeOpen, setPurgeOpen] = useState(false);
  const [purgeDays, setPurgeDays] = useState("30");
  const [purgeSlug, setPurgeSlug] = useState("");

  if (!canAdmin) {
    return (
      <Card title="Backup & restore">
        <p role="note">Backup, restore, garbage collection, and quarantine
          purge require git:admin.</p>
      </Card>
    );
  }

  const run = async (fn: () => Promise<any>, describe: (d: AnyObj) => string) => {
    if (busy) return false;
    setBusy(true);
    try {
      const res = await fn();
      if (!res.ok) { toast.error(safeGitError(res.error.code)); return false; }
      const d: AnyObj = (res.data ?? {}) as AnyObj;
      setResult(describe(d));
      toast.success("Done");
      await backups.reload();
      await quarantine.reload();
      onChanged?.();
      return true;
    } finally { setBusy(false); }
  };

  const backupItems = arr(backups.data, "items", "backups");
  const quarantineItems = arr(quarantine.data, "items", "quarantine");

  return (
    <>
      <Card title="Backup & restore">
        <p>Bundle-per-repo backup under the writer lock, with a hashed
          manifest and journal. Restore is staged and verified (manifest
          and bundle hashes, bundle verify, mirror clone, fsck, ref-map
          equality) before anything is swapped into place; a mismatched
          backup pair is refused unless forced with the typed confirm.
          Existing repository directories are quarantined, never deleted
          or silently adopted. Partial restores report every repository.</p>
        <div style={rowStyle}>
          <Button variant="primary" disabled={busy}
            onClick={() => void run(
              () => getApi().createGitBackup(slug ? { slug } : {}),
              (d) => `Backup ${str(d, "journalId") ?? ""} completed ` +
                `(${arr(d, "repos").length} repo(s), manifest ` +
                `${shortSha(str(d, "manifestSha256"))}).`)}>
            {slug ? `Back up ${slug}` : "Back up all repositories"}
          </Button>
          {slug ? (
            <Button disabled={busy}
              onClick={() => void run(
                () => getApi().createGitBackup({}),
                (d) => `Backup ${str(d, "journalId") ?? ""} completed ` +
                  `(${arr(d, "repos").length} repo(s)).`)}>
              Back up all repositories
            </Button>
          ) : null}
          <Button disabled={busy}
            onClick={() => void run(
              () => getApi().runGitGc(slug ? { slug } : {}),
              (d) => arr(d, "items").map((i) =>
                `${str(i, "slug") ?? "repo"}: ${str(i, "outcome") ?? "?"} ` +
                `${fmtBytes(num(i, "sizeBeforeBytes"))} → ` +
                `${fmtBytes(num(i, "sizeAfterBytes"))}`).join("; ") || "gc done.")}>
            {slug ? `Run gc on ${slug}` : "Run gc on all repositories"}
          </Button>
        </div>
        {result ? <p role="status">{result}</p> : null}
        {backups.loading && !backups.data ? <LoadingState label="Loading backups" />
          : backups.error ? <TabError error={backups.error} what="Backups"
              onRetry={() => void backups.reload()} />
          : backupItems.length === 0 ? (
            <EmptyState title="No backups yet"
              description="Create the first bundle backup above. Only completed backups are restorable." />
          ) : (
            <div className="table-scroll">
              <table className="data-table">
                <thead><tr>
                  <th scope="col">Journal</th><th scope="col">Kind</th>
                  <th scope="col">State</th><th scope="col">Manifest</th>
                  <th scope="col">When</th><th scope="col">Actions</th>
                </tr></thead>
                <tbody>
                  {backupItems.map((bItem, i) => (
                    <tr key={str(bItem, "id") ?? i}>
                      <td className="mono">{shortSha(str(bItem, "id"))}</td>
                      <td>{str(bItem, "kind") ?? "—"}</td>
                      <td><Badge tone={stateTone(str(bItem, "state"))}>
                        {str(bItem, "state") ?? "unknown"}</Badge></td>
                      <td className="mono">{shortSha(str(bItem, "manifestSha256"))}</td>
                      <td>{fmtWhen(str(bItem, "createdAt", "created_at"))}</td>
                      <td>
                        {bool(bItem, "restorable") ? (
                          <Button variant="danger" disabled={busy}
                            onClick={() => { setForceRestore(false); setRestoreTarget(bItem); }}>
                            Restore…
                          </Button>
                        ) : null}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
      </Card>

      <Card title="Quarantine">
        <p>Soft-deleted repositories, orphan/preserved directories, and
          stale receive-quarantine. Purge is permanent and needs the
          typed confirm; fresh quarantines are kept by the retention
          cutoff unless one repository is selected by slug.</p>
        {quarantine.loading && !quarantine.data
          ? <LoadingState label="Loading quarantine" />
          : quarantine.error ? <TabError error={quarantine.error} what="Quarantine"
              onRetry={() => void quarantine.reload()} />
          : quarantineItems.length === 0 ? (
            <EmptyState title="Quarantine is empty"
              description="Deleted repositories land here first; nothing is waiting to be purged." />
          ) : (
            <div className="table-scroll">
              <table className="data-table">
                <thead><tr>
                  <th scope="col">Kind</th><th scope="col">Repository / name</th>
                  <th scope="col">Age</th><th scope="col">Size</th>
                </tr></thead>
                <tbody>
                  {quarantineItems.map((q, i) => (
                    <tr key={`${str(q, "kind")}-${str(q, "slug", "name") ?? i}`}>
                      <td>{str(q, "kind") ?? "—"}</td>
                      <td className="mono">{str(q, "slug", "name") ?? "—"}</td>
                      <td>{num(q, "ageDays") === null ? "—"
                        : `${(num(q, "ageDays") ?? 0).toFixed(1)} d`}</td>
                      <td>{fmtBytes(num(q, "sizeBytes"))}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        <TextField id="git-purge-days" label="Purge older than (days; 0 = all)"
          value={purgeDays} onChange={(e) => setPurgeDays(e.target.value)}
          autoComplete="off" inputMode="numeric" />
        <TextField id="git-purge-slug"
          label="Or purge one quarantined repository by slug (any age)"
          value={purgeSlug} onChange={(e) => setPurgeSlug(e.target.value)}
          autoComplete="off" />
        <Button variant="danger" disabled={busy}
          onClick={() => setPurgeOpen(true)}>Purge quarantine…</Button>
      </Card>

      <ConfirmDialog
        open={restoreTarget !== null}
        title="Restore from this backup?"
        description={
          <>
            <p>Every repository in the backup is staged and verified
            first, then swapped into place with its protection rules and
            consumer pins. Current directories are moved to quarantine,
            not deleted. A partial restore reports each repository —
            nothing is silently skipped.</p>
            <label>
              <input type="checkbox" checked={forceRestore}
                onChange={(e) => setForceRestore(e.target.checked)} />{" "}
              Force a mismatched backup pair (manifest/journal/schema
              mismatch; audited). Bundle or ref-map integrity failures
              are never forced.
            </label>
          </>
        }
        confirmLabel="Restore backup"
        requireTypedText="RESTORE"
        typedTextLabel="Type RESTORE to confirm"
        loading={busy}
        onCancel={() => setRestoreTarget(null)}
        onConfirm={() => {
          const journalId = str(restoreTarget, "id") ?? "";
          void run(
            () => getApi().restoreGitBackup({
              journalId, confirm: "RESTORE", force: forceRestore,
            }),
            (d) => `Restore ${str(d, "state") ?? "?"}: ` +
              `${num(d, "restored") ?? 0} restored, ${num(d, "failed") ?? 0} failed` +
              (bool(d, "forced") ? " (forced mismatched pair)" : "") + ". " +
              arr(d, "outcomes").map((o) =>
                `${str(o, "slug") ?? "repo"}: ${str(o, "outcome") ?? "?"}` +
                (str(o, "reason") ? ` (${str(o, "reason")})` : "")).join("; "),
          ).then((ok) => { if (ok) setRestoreTarget(null); });
        }}
      />
      <ConfirmDialog
        open={purgeOpen}
        title="Purge quarantine permanently?"
        description={
          <>This permanently deletes {purgeSlug.trim()
            ? <>the quarantined repository <span className="mono">{purgeSlug.trim()}</span></>
            : <>quarantined items older than {purgeDays || "30"} day(s),
              including orphan and stale receive-quarantine directories</>}.
          It cannot be undone. Active repositories are never purged.</>
        }
        confirmLabel="Purge permanently"
        requireTypedText="PURGE"
        typedTextLabel="Type PURGE to confirm"
        loading={busy}
        onCancel={() => setPurgeOpen(false)}
        onConfirm={() => {
          const days = Number(purgeDays);
          void run(
            () => getApi().purgeGitQuarantine(purgeSlug.trim()
              ? { confirm: "PURGE", slug: purgeSlug.trim() }
              : { confirm: "PURGE", olderThanDays: Number.isFinite(days) ? days : 30 }),
            (d) => `Purged ${arr(d, "purged").length} item(s); ` +
              `${arr(d, "kept").length} kept by retention.`,
          ).then((ok) => { if (ok) { setPurgeOpen(false); setPurgeSlug(""); } });
        }}
      />
    </>
  );
}
