import { useCallback, useEffect, useRef, useState } from "react";
import type { Session } from "../App";
import { Badge, Button, Card, PageHeader } from "../components/primitives";
import { getApi } from "../lib/api";
import { navigate } from "../lib/router";
import {
  ProfileSecondary,
  ProfileStaleBanner,
  ProfileWorkspace,
} from "./ProfileWorkspace";
import { HelpSecondary, HelpWorkspace } from "./HelpWorkspace";

/**
 * Help & Shortcuts and Profile & API Tokens.
 *
 * Profile shows only what the session actually holds. API tokens
 * exist (#34): they are managed in Settings > API Tokens, are
 * scoped to a subset of the owner's role, and authenticate Git
 * smart HTTP when that surface is enabled. The REST API
 * (/api/v1, T3) does not exist yet — the page says so plainly.
 */

export function HelpPage() {
  return (
    <HelpWorkspace>
    <div className="studio-view">
      <PageHeader
        title="Help & Shortcuts"
        description="Keyboard shortcuts that exist in this build, and the shortest honest path through Automation Studio."
      />
      <div className="studio-view-grid">
        <Card title="Shell shortcuts">
          <table className="studio-shortcuts">
            <tbody>
              <tr><td><kbd>Ctrl/Cmd+K</kbd></td><td>Command palette — go to a page, search, theme, density, sidebar (fires even while typing; it is the shell’s own shortcut)</td></tr>
              <tr><td><kbd>↑</kbd> <kbd>↓</kbd></td><td>Move between sidebar items (when the sidebar has focus)</td></tr>
              <tr><td><kbd>Home</kbd> <kbd>End</kbd></td><td>First / last sidebar item</td></tr>
              <tr><td><kbd>Esc</kbd></td><td>Close dialog or command palette</td></tr>
            </tbody>
          </table>
        </Card>
        <Card title="Builder shortcuts">
          <table className="studio-shortcuts">
            <tbody>
              <tr><td><kbd>Ctrl/Cmd+S</kbd></td><td>Save version</td></tr>
              <tr><td><kbd>Ctrl/Cmd+Z</kbd></td><td>Undo draft edit</td></tr>
              <tr><td><kbd>Shift+Ctrl/Cmd+Z</kbd> or <kbd>Ctrl/Cmd+Y</kbd></td><td>Redo draft edit</td></tr>
              <tr><td><kbd>Delete</kbd></td><td>Delete selected step</td></tr>
              <tr><td><kbd>?</kbd></td><td>Shortcuts list inside the Builder</td></tr>
            </tbody>
          </table>
          <p className="studio-sub">
            Undo/redo cover draft edits in this session only; saving still mints a new engine
            version. Undo, redo, Delete and ? never fire while you are typing in a field;
            Ctrl/Cmd+S saves only in the Builder and only with manage permission.
          </p>
        </Card>
        <HelpSecondary title="Automation Studio in five steps">
          <ol className="studio-help-steps">
            <li>
              <button type="button" className="link-button" onClick={() => navigate("/app/studio/home")}>Studio Home</button>
              {" "}— check the getting-started list; it reflects live engine data.
            </li>
            <li>
              <button type="button" className="link-button" onClick={() => navigate("/app/studio/templates")}>Templates</button>
              {" "}or the Builder — load a starter draft or build from the catalogue palette.
            </li>
            <li>Validate, then Run simulation — local and honest: no device, ticket or audit record is touched.</li>
            <li>Save version, then Publish (enable) so its trigger can start runs.</li>
            <li>
              Watch{" "}
              <button type="button" className="link-button" onClick={() => navigate("/app/studio/runs")}>Runs</button>
              {" "}and decide waiting work in{" "}
              <button type="button" className="link-button" onClick={() => navigate("/app/studio/approvals")}>Approvals</button>
              {" "}— a workflow can wait for approval, but can never approve itself.
            </li>
          </ol>
        </HelpSecondary>
        <HelpSecondary title="Where things live">
          <ul className="studio-plain-list">
            <li><button type="button" className="link-button" onClick={() => navigate("/app/studio/library")}>Library</button> — every definition, enable/disable</li>
            <li><button type="button" className="link-button" onClick={() => navigate("/app/studio/versions")}>Versions</button> — immutable history, load an old version as a draft</li>
            <li><button type="button" className="link-button" onClick={() => navigate("/app/studio/triggers")}>Triggers</button> — event types and what is bound to them</li>
            <li><button type="button" className="link-button" onClick={() => navigate("/app/studio/catalogue")}>Action Catalogue</button> — actions, permissions, NEVER list</li>
            <li><button type="button" className="link-button" onClick={() => navigate("/app/settings")}>Settings</button> — application, operational and update controls</li>
          </ul>
        </HelpSecondary>
      </div>
      <HelpSecondary title="What this page does not do">
        <p>
          There is no support desk, external documentation portal or
          ticket system behind this page, and no shortcut beyond the
          ones listed above exists in this build. If a page shows
          unknown, unavailable or stale, that is its honest state —
          never healthy, empty or zero.
        </p>
      </HelpSecondary>
    </div>
    </HelpWorkspace>
  );
}

export function ProfilePage({ session }: { session: Session }) {
  const [verifying, setVerifying] = useState(false);
  const [verifiedAt, setVerifiedAt] = useState<string | null>(null);
  const [stale, setStale] = useState(false);
  const verifySeq = useRef(0);

  // Re-verification only asks the engine whether the
  // sign-in session is still valid (auth.me via
  // refreshSession). It never rewrites the displayed
  // snapshot; failure labels that snapshot stale.
  const verify = useCallback(async () => {
    if (session.preview) return;
    const seq = ++verifySeq.current;
    setVerifying(true);
    let ok = false;
    try {
      ok = await getApi().refreshSession();
    } catch {
      ok = false;
    }
    if (seq !== verifySeq.current) return;
    setVerifying(false);
    if (ok) {
      setVerifiedAt(new Date().toLocaleTimeString());
      setStale(false);
    } else {
      setStale(true);
    }
  }, [session.preview]);

  useEffect(() => {
    void verify();
    return () => {
      verifySeq.current += 1;
    };
  }, [verify]);

  return (
    <ProfileWorkspace>
    <div className="studio-view">
      <PageHeader
        title="Profile & API Tokens"
        description="Your signed-in identity as the engine reported it at sign-in, and the honest state of API access."
      />
      <ProfileStaleBanner stale={stale} verifiedAt={verifiedAt} />
      <div className="studio-view-grid">
        <Card title="Profile">
          <dl className="studio-kv">
            <dt>Display name</dt><dd>{session.displayName || "Unknown — not reported"}</dd>
            <dt>Username</dt><dd>{session.username || "Unknown — not reported"}</dd>
            <dt>Roles</dt><dd>{session.roles.length ? session.roles.join(", ") : "None assigned"}</dd>
            <dt>Mode</dt>
            <dd>
              {session.preview ? (
                <Badge tone="info">Design preview — not authentication</Badge>
              ) : stale ? (
                <Badge tone="warning">Signed in — snapshot stale</Badge>
              ) : (
                <Badge tone="ok">Signed in</Badge>
              )}
            </dd>
            <dt>MFA</dt>
            <dd>
              {session.preview
                ? "Unknown in design preview — not authentication"
                : session.mfaSetupRequired
                  ? "Required for your role, not yet set up"
                  : "No setup required by this session"}
            </dd>
            <dt>Session</dt>
            <dd>
              {session.preview
                ? "Not verified — design preview has no engine session"
                : verifying
                  ? "Re-verifying with the engine…"
                  : verifiedAt && !stale
                    ? `Engine confirmed this session is still valid at ${verifiedAt}; identity, roles and permissions above remain the sign-in snapshot`
                    : stale
                      ? "Could not be re-verified — snapshot may no longer be current"
                      : "Not yet re-verified"}
            </dd>
          </dl>
          <div className="studio-row-actions">
            {!session.preview && (
              <Button variant="ghost" disabled={verifying} onClick={() => void verify()}>
                {verifying ? "Verifying…" : "Verify session"}
              </Button>
            )}
            <Button variant="ghost" onClick={() => navigate("/app/mfa")}>MFA management</Button>
            <Button variant="ghost" onClick={() => navigate("/change-password")}>Change password</Button>
            <Button variant="ghost" onClick={() => navigate("/app/sessions")}>Sessions</Button>
          </div>
          <p className="studio-sub">
            Permissions ({session.permissions.length}):{" "}
            {session.permissions.length ? session.permissions.join(", ") : "none granted to this session"}
          </p>
          <p className="studio-sub">
            Permissions are presentation only here — the engine enforces
            them on every request, and a permission changed since sign-in
            is only picked up by signing in again.
          </p>
        </Card>
        <Card title="API tokens">
          <Badge tone="ok">Available</Badge>
          <p>
            API tokens are managed in Settings &gt; API Tokens. A token is a
            scoped credential — a subset of your own role's permissions,
            with a mandatory expiry — shown once at creation and stored
            only as a hash. Tokens authenticate Git smart HTTP (clone /
            fetch / push, username + token as password) when an
            administrator has enabled that surface. The REST API
            (<code>/api/v1</code>) is not available yet (issue #34 T3).
          </p>
          <div className="studio-row-actions">
            <Button variant="ghost" onClick={() => navigate("/app/settings?tab=api-tokens")}>
              API Tokens in Settings
            </Button>
            <Button variant="ghost" onClick={() => navigate("/app/vault")}>Vault</Button>
            <Button variant="ghost" onClick={() => navigate("/app/secrets")}>Secret References</Button>
          </div>
        </Card>
      </div>
      <ProfileSecondary title="What API tokens do and do not do">
        <p>
          A token is never a copy of your password, session or MFA
          secret, and never a way around the permissions above: its
          scopes cannot exceed your role, git:admin is never
          token-grantable, and revoking a token stops it immediately.
          Over plain HTTP on a LAN a token can be sniffed by anyone on
          the segment, which is why Git transport over non-loopback
          HTTP needs an administrator's time-boxed plaintext
          acknowledgement — prefer loopback or an HTTPS origin.
        </p>
      </ProfileSecondary>
      <ProfileSecondary title="Where secrets live today">
        <p>
          Secrets that exist today are managed as references, never shown as values in
          workflows: workflow steps use <code>$secretRef</code>, resolved by the engine at
          dispatch for bound consumers only. Vault holds the values;
          Secret References names them. Neither is an API token.
        </p>
      </ProfileSecondary>
    </div>
    </ProfileWorkspace>
  );
}
