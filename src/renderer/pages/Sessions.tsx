import { useCallback, useEffect, useState } from "react";
import { Badge, Button, PageHeader } from "../components/primitives";
import {
  ConfirmDialog,
  ErrorState,
  LoadingState,
  Skeleton,
} from "../components/feedback";
import { DataTable, type Column } from "../components/Table";
import { getApi, getCurrentSession, hasPermission, isDesignPreview } from "../lib/api";
import { IdentityWorkspace } from "./IdentityWorkspace";
import { useToast } from "../lib/toast";
import type { ApiError, SessionInfo } from "../../shared/ipc";

const PREVIEW_SESSIONS: SessionInfo[] = [
  {
    id: "pv0001-8f3a2c1d9e7b",
    username: "preview-admin",
    createdAt: "2026-11-30T09:14:00Z",
    lastActivityAt: "2026-11-30T10:02:00Z",
    expiresAt: "2026-11-30T17:14:00Z",
    authMethod: "password + TOTP",
    mfaVerified: true,
    state: "active",
  },
  {
    id: "pv0002-4b7d91e3a5c2",
    username: "preview-neteng-1",
    createdAt: "2026-11-30T08:52:00Z",
    lastActivityAt: "2026-11-30T09:58:00Z",
    expiresAt: "2026-11-30T16:52:00Z",
    authMethod: "password + TOTP",
    mfaVerified: true,
    state: "active",
  },
  {
    id: "pv0003-19c5e8f2b6d4",
    username: "preview-neteng-2",
    createdAt: "2026-11-30T07:30:00Z",
    lastActivityAt: "2026-11-30T08:11:00Z",
    expiresAt: "2026-11-30T15:30:00Z",
    authMethod: "password",
    mfaVerified: false,
    state: "active",
  },
  {
    id: "pv0004-6a2f8c4d1e9b",
    username: "preview-approver-1",
    createdAt: "2026-11-29T11:05:00Z",
    lastActivityAt: "2026-11-29T15:40:00Z",
    expiresAt: "2026-11-29T19:05:00Z",
    authMethod: "password + TOTP",
    mfaVerified: true,
    state: "expired",
  },
  {
    id: "pv0005-3d9e1a7f5b8c",
    username: "preview-readonly-1",
    createdAt: "2026-11-28T09:00:00Z",
    lastActivityAt: "2026-11-28T09:20:00Z",
    expiresAt: "2026-11-28T17:00:00Z",
    authMethod: "password",
    mfaVerified: false,
    state: "revoked",
  },
  {
    id: "pv0006-7c4b2d9e1f6a",
    username: "preview-neteng-1",
    createdAt: "2026-11-27T13:22:00Z",
    lastActivityAt: "2026-11-27T14:05:00Z",
    expiresAt: "2026-11-27T21:22:00Z",
    authMethod: "password + recovery code",
    mfaVerified: true,
    state: "expired",
  },
];

function formatDate(value: string): string {
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString();
}

/** Session ids are never shown in full — only a truncated identifier. */
function truncatedId(id: string): string {
  return `${id.slice(0, 12)}…`;
}

export function SessionsPage() {
  const { notify } = useToast();
  const [realRows, setRealRows] = useState<SessionInfo[]>([]);
  const [previewRows, setPreviewRows] = useState<SessionInfo[]>(
    isDesignPreview ? PREVIEW_SESSIONS : [],
  );
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [backendAvailable, setBackendAvailable] = useState(true);
  const [selectedKeys, setSelectedKeys] = useState<string[]>([]);
  const [confirmAction, setConfirmAction] = useState<
    | { kind: "revoke"; session: SessionInfo }
    | { kind: "revoke-selected"; ids: string[] }
    | { kind: "revoke-user"; username: string }
    | { kind: "revoke-all" }
    | null
  >(null);

  const rows = isDesignPreview ? previewRows : realRows;
  /** Backend-driven permission: the engine enforces `session:revoke`. */
  const canRevoke = isDesignPreview || hasPermission("session:revoke");
  const ownSessionId = getCurrentSession()?.sessionId ?? "";

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    const api = getApi();
    const [statusRes, sessionsRes] = await Promise.all([
      api.getStatus(),
      api.listSessions(),
    ]);
    if (!statusRes.ok) {
      setError(statusRes.error);
    } else {
      setBackendAvailable(statusRes.data.backendAvailable);
      if (!sessionsRes.ok) setError(sessionsRes.error);
      else setRealRows(sessionsRes.data);
    }
    setLoading(false);
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const runConfirmedAction = async () => {
    if (!confirmAction) return;
    if (isDesignPreview) {
    switch (confirmAction.kind) {
      case "revoke":
        setPreviewRows((prev) =>
          prev.map((s) =>
            s.id === confirmAction.session.id
              ? { ...s, state: "revoked" as const }
              : s,
          ),
        );
        break;
      case "revoke-selected":
        setPreviewRows((prev) =>
          prev.map((s) =>
            confirmAction.ids.includes(s.id)
              ? { ...s, state: "revoked" as const }
              : s,
          ),
        );
        setSelectedKeys([]);
        break;
      case "revoke-user":
        setPreviewRows((prev) =>
          prev.map((s) =>
            s.username === confirmAction.username && s.state === "active"
              ? { ...s, state: "revoked" as const }
              : s,
          ),
        );
        break;
      case "revoke-all":
        setPreviewRows((prev) =>
          prev.map((s) =>
            s.state === "active" ? { ...s, state: "revoked" as const } : s,
          ),
        );
        break;
    }
    notify("success", "Preview only — no backend change was made");
      setConfirmAction(null);
      return;
    }
    const api = getApi();
    const action = confirmAction;
    setConfirmAction(null);
    let res;
    let revokedOwn = false;
    switch (action.kind) {
      case "revoke":
        revokedOwn = action.session.id === ownSessionId;
        res = await api.revokeSession(action.session.id);
        break;
      case "revoke-selected":
        revokedOwn = action.ids.includes(ownSessionId);
        for (const id of action.ids) {
          res = await api.revokeSession(id);
          if (!res.ok) break;
        }
        setSelectedKeys([]);
        break;
      case "revoke-user":
        // Engine excludes the caller's current session.
        res = await api.revokeUserSessions(action.username);
        break;
      case "revoke-all":
        // Engine revokes every OTHER active session; yours stays.
        res = await api.revokeAllSessions();
        break;
      default:
        return;
    }
    if (!res || !res.ok) {
      notify("error", res && !res.ok ? res.error.message : "The action could not be completed.");
      return;
    }
    // Revoking your own session signs you out: the engine no longer
    // accepts it, so the app clears it instead of showing stale data.
    if (revokedOwn) {
      notify("success", "Session revoked. You have been signed out.");
      await api.logout();
      return;
    }
    notify("success", "Session(s) revoked.");
    await load();
  };

  const confirmDescription = (): string => {
    if (!confirmAction) return "";
    switch (confirmAction.kind) {
      case "revoke":
        return `Revoke the session ${truncatedId(confirmAction.session.id)} for ${confirmAction.session.username}? They will have to sign in again.`;
      case "revoke-selected":
        return `Revoke ${confirmAction.ids.length} selected session(s)? Those users will have to sign in again.`;
      case "revoke-user":
        return `Revoke all active sessions for ${confirmAction.username}? They will have to sign in again on every device. Your current session is kept.`;
      case "revoke-all":
        return "Revoke every other active session? All other signed-in users will have to sign in again. Your current session is kept.";
    }
  };

  const columns: Column<SessionInfo>[] = [
    {
      key: "username",
      header: "User",
      sortable: true,
      sortValue: (r) => r.username,
      render: (r) => <span className="mono">{r.username}</span>,
    },
    {
      key: "id",
      header: "Session ID",
      render: (r) => (
        <span className="mono" title="Truncated session identifier">
          {truncatedId(r.id)}
        </span>
      ),
    },
    {
      key: "created",
      header: "Created",
      sortable: true,
      sortValue: (r) => r.createdAt,
      render: (r) => formatDate(r.createdAt),
    },
    {
      key: "lastActivity",
      header: "Last activity",
      sortable: true,
      sortValue: (r) => r.lastActivityAt,
      render: (r) => formatDate(r.lastActivityAt),
    },
    {
      key: "expires",
      header: "Expires",
      sortable: true,
      sortValue: (r) => r.expiresAt,
      hideable: true,
      render: (r) => formatDate(r.expiresAt),
    },
    {
      key: "authMethod",
      header: "Auth method",
      render: (r) => r.authMethod,
    },
    {
      key: "mfa",
      header: "MFA",
      render: (r) => (
        <Badge tone={r.mfaVerified ? "ok" : "muted"}>
          {r.mfaVerified ? "Verified" : "Not verified"}
        </Badge>
      ),
    },
    {
      key: "state",
      header: "State",
      render: (r) => (
        <Badge
          tone={
            r.state === "active"
              ? "ok"
              : r.state === "revoked"
                ? "danger"
                : "muted"
          }
        >
          {r.state}
        </Badge>
      ),
    },
    {
      key: "actions",
      header: "Actions",
      render: (r) => (
        <>
          <Button
            disabled={r.state !== "active" || !canRevoke}
            title={canRevoke ? undefined : "Requires the session:revoke permission."}
            onClick={() => setConfirmAction({ kind: "revoke", session: r })}
          >
            Revoke
          </Button>{" "}
          <Button
            disabled={r.state !== "active" || !canRevoke}
            title={canRevoke ? undefined : "Requires the session:revoke permission."}
            onClick={() =>
              setConfirmAction({ kind: "revoke-user", username: r.username })
            }
          >
            Revoke all for user
          </Button>
        </>
      ),
    },
  ];

  return (
    <IdentityWorkspace active="sessions">
      <PageHeader drawingNo="MOL-SE-001"
        title="Sessions"
        description="Authenticated sessions. Sessions are issued and revoked by the Rust AAA engine."
        actions={
          <Button
            variant="danger"
            disabled={!canRevoke}
            title={canRevoke ? undefined : "Requires the session:revoke permission."}
            onClick={() => setConfirmAction({ kind: "revoke-all" })}
          >
            Revoke all others
          </Button>
        }
      />
      {isDesignPreview ? (
        <p className="form-note" role="note">
          <Badge tone="info">Design preview data — not real operational data</Badge>
        </p>
      ) : null}
      {loading ? (
        <>
          <LoadingState label="Loading sessions…" />
          <Skeleton lines={4} label="Loading sessions" />
        </>
      ) : error ? (
        <ErrorState
          title={
            error.code === "PERMISSION_DENIED"
              ? "You don't have permission to view sessions"
              : error.code === "AUTH_SERVICE_UNAVAILABLE" ||
                  error.code === "NOT_CONFIGURED"
                ? "Sessions are unavailable"
                : "Could not load sessions"
          }
          description={
            error.code === "PERMISSION_DENIED"
              ? "Your account is not allowed to list sessions. Ask an administrator for access."
              : error.code === "AUTH_SERVICE_UNAVAILABLE" ||
                  error.code === "NOT_CONFIGURED"
                ? "The session list could not be loaded because the AAA engine is unavailable. It may have stopped — use Restart engine on the Service Health page and try again."
                : "The session list could not be loaded."
          }
          onRetry={() => void load()}
        />
      ) : (
        <>
          {!isDesignPreview && !backendAvailable ? (
            <p className="form-note" role="note">
              The Rust AAA engine is unavailable, so no sessions exist yet.
              Install and configure the engine to record sessions; you can
              check service status on the Health page.
            </p>
          ) : null}
          <DataTable<SessionInfo>
            columns={columns}
            rows={rows}
            rowKey={(r) => r.id}
            searchPlaceholder="Search sessions"
            searchText={(r) =>
              `${r.username} ${truncatedId(r.id)} ${r.authMethod} ${r.state}`
            }
            emptyTitle="No sessions recorded"
            emptyDescription="No sessions exist yet. Sessions are recorded by the Rust AAA engine."
            filters={[
              {
                key: "state",
                label: "State",
                options: ["active", "expired", "revoked"],
                getValue: (r) => r.state,
              },
              {
                key: "authMethod",
                label: "Auth method",
                options: [
                  "password",
                  "password + TOTP",
                  "password + recovery code",
                ],
                getValue: (r) => r.authMethod,
              },
            ]}
            selectable
            selectedKeys={selectedKeys}
            onSelectionChange={setSelectedKeys}
            selectionActions={
              <Button
                variant="danger"
                disabled={selectedKeys.length === 0}
                onClick={() =>
                  setConfirmAction({
                    kind: "revoke-selected",
                    ids: selectedKeys,
                  })
                }
              >
                Revoke selected
              </Button>
            }
            loading={false}
          />
        </>
      )}
      <ConfirmDialog
        open={confirmAction !== null}
        title="Revoke session?"
        description={confirmDescription()}
        confirmLabel="Revoke"
        onConfirm={() => void runConfirmedAction()}
        onCancel={() => setConfirmAction(null)}
      />
    </IdentityWorkspace>
  );
}
