import type { Session } from "../App";
import { Badge, Button, Card, PageHeader } from "../components/primitives";
import { navigate } from "../lib/router";

/**
 * Help & Shortcuts and Profile & API Tokens.
 *
 * Profile shows only what the session actually holds. API tokens are
 * an honest placeholder: the public API (issue #34) does not exist
 * yet, so there is nothing to mint, list or revoke here — the page
 * says so instead of faking a token manager. Secrets that exist
 * today live in Vault / Secret References.
 */

export function HelpPage() {
  return (
    <div className="studio-view">
      <PageHeader
        title="Help & Shortcuts"
        description="Keyboard shortcuts that exist in this build, and the shortest honest path through Automation Studio."
      />
      <div className="studio-view-grid">
        <Card title="Shell shortcuts">
          <table className="studio-shortcuts">
            <tbody>
              <tr><td><kbd>Ctrl/Cmd+K</kbd></td><td>Command palette — go to a page, search, theme, density, sidebar</td></tr>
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
              <tr><td><kbd>Shift+Ctrl/Cmd+Z</kbd></td><td>Redo draft edit</td></tr>
              <tr><td><kbd>Delete</kbd></td><td>Delete selected step</td></tr>
              <tr><td><kbd>?</kbd></td><td>Shortcuts list inside the Builder</td></tr>
            </tbody>
          </table>
          <p className="studio-sub">
            Undo/redo cover draft edits in this session only; saving still mints a new engine
            version. Shortcuts never fire while you are typing in a field.
          </p>
        </Card>
        <Card title="Automation Studio in five steps">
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
        </Card>
        <Card title="Where things live">
          <ul className="studio-plain-list">
            <li><button type="button" className="link-button" onClick={() => navigate("/app/studio/library")}>Library</button> — every definition, enable/disable</li>
            <li><button type="button" className="link-button" onClick={() => navigate("/app/studio/versions")}>Versions</button> — immutable history, load an old version as a draft</li>
            <li><button type="button" className="link-button" onClick={() => navigate("/app/studio/triggers")}>Triggers</button> — event types and what is bound to them</li>
            <li><button type="button" className="link-button" onClick={() => navigate("/app/studio/catalogue")}>Action Catalogue</button> — actions, permissions, NEVER list</li>
            <li><button type="button" className="link-button" onClick={() => navigate("/app/settings")}>Settings</button> — application, operational and update controls</li>
          </ul>
        </Card>
      </div>
    </div>
  );
}

export function ProfilePage({ session }: { session: Session }) {
  return (
    <div className="studio-view">
      <PageHeader
        title="Profile & API Tokens"
        description="Your signed-in identity as the engine reports it, and the honest state of API access."
      />
      <div className="studio-view-grid">
        <Card title="Profile">
          <dl className="studio-kv">
            <dt>Display name</dt><dd>{session.displayName}</dd>
            <dt>Username</dt><dd>{session.username}</dd>
            <dt>Roles</dt><dd>{session.roles.length ? session.roles.join(", ") : "None assigned"}</dd>
            <dt>Mode</dt>
            <dd>
              {session.preview ? (
                <Badge tone="info">Design preview — not authentication</Badge>
              ) : (
                <Badge tone="ok">Signed in</Badge>
              )}
            </dd>
            <dt>MFA</dt>
            <dd>
              {session.mfaSetupRequired
                ? "Required for your role, not yet set up"
                : "No setup required by this session"}
            </dd>
          </dl>
          <div className="studio-row-actions">
            <Button variant="ghost" onClick={() => navigate("/app/mfa")}>MFA management</Button>
            <Button variant="ghost" onClick={() => navigate("/change-password")}>Change password</Button>
            <Button variant="ghost" onClick={() => navigate("/app/sessions")}>Sessions</Button>
          </div>
          <p className="studio-sub">
            Permissions ({session.permissions.length}):{" "}
            {session.permissions.length ? session.permissions.join(", ") : "none granted to this session"}
          </p>
        </Card>
        <Card title="API tokens">
          <Badge tone="warning">Not available yet</Badge>
          <p>
            There is no public API token to create, list or revoke in this build. The public
            API is planned work (issue #34); until it ships, programmatic access goes through
            the signed-in session only, and this page will not pretend otherwise.
          </p>
          <p className="studio-sub">
            Secrets that exist today are managed as references, never shown as values in
            workflows: workflow steps use <code>$secretRef</code>, resolved by the engine at
            dispatch for bound consumers only.
          </p>
          <div className="studio-row-actions">
            <Button variant="ghost" onClick={() => navigate("/app/vault")}>Vault</Button>
            <Button variant="ghost" onClick={() => navigate("/app/secrets")}>Secret References</Button>
          </div>
        </Card>
      </div>
    </div>
  );
}
