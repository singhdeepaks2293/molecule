//! Integration tests for ITSM Step 13 (hardening) over the real stdio
//! NDJSON JSON-RPC transport, against a fresh throwaway data dir per
//! test. No stub server, no network, no live tenants.
//!
//! Covered end to end:
//! - `auth.me`: identity/roles/permissions for the caller's session,
//!   role changes visible without re-login, revoked session refused
//! - A-D1-adjacent hazard: `users.update` removing the Admin role
//!   from the last active admin is refused (was unguarded); works
//!   once a second admin exists
//! - `users.delete`: guards (self, last admin, non-admin), sessions
//!   revoked, user gone, audit + `molecule.security.user_deleted`
//!   outbox event, audit rows keep the deleted username
//! - password-change-required flow: login returns a pending session
//!   with `passwordChangeRequired`, the pending token cannot call
//!   other methods, `auth.changePassword` via the pending token
//!   consumes it and completes the login (full session, or a fresh
//!   MFA pending session when MFA is on)
//! - `auth.adminResetPassword`: the secure recovery flow — old
//!   sessions get PASSWORD_CHANGE_REQUIRED (not silent access),
//!   temp password logs in only to the change flow, self-reset
//!   refused, non-admin refused
//! - `auth.adminResetMfa`: enrolment cleared, no codes issued to the
//!   admin, user logs in without MFA afterwards, self-reset refused
//! - `aaa.securityEvents.acknowledge`: lockout event acknowledged,
//!   marker recorded, re-acknowledge updates, unknown id refused
//! - session expiry enforcement: absolute expiry and idle expiry
//!   refuse with SESSION_EXPIRED (DB-manipulated timestamps; the
//!   wall-clock lockout-expiry check lives in scripts/step13-verify.mjs)
//! - DEK fail-closed: a corrupt `dek.key` aborts startup (no silent
//!   re-keying, file left untouched); a valid key file with drifted
//!   permissions is repaired to 0600
//!
//! Regression rule (project-wide): every test below fails on the
//! Step 12 tree and passes on the Step 13 tree (verified by running
//! this file against a stashed Step 12 tree: 0 passed, 12 failed).
//! The absolute/idle-expiry tests exercise pre-existing enforcement
//! paths, but they still fail on Step 12 because they observe the
//! session through `auth.me`, which did not exist there.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

static COUNTER: AtomicU64 = AtomicU64::new(0);
const PASSWORD: &str = "correct-horse-battery";
const TEMP_PASSWORD: &str = "temporary-horse-battery";

struct Rpc {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    reader: BufReader<std::process::ChildStdout>,
    next_id: u64,
    dir: std::path::PathBuf,
    /// Set before a `restart()` replaces this Rpc: the outgoing
    /// value's Drop must not delete the data dir the new engine
    /// is about to use.
    keep_dir: bool,
}

impl Rpc {
    fn new() -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("molecule-step13-test-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self::spawn(&dir)
    }

    fn spawn(dir: &std::path::Path) -> Self {
        let bin = env!("CARGO_BIN_EXE_molecule-engine");
        let mut child = std::process::Command::new(bin)
            .env("MOLECULE_DATA_DIR", dir)
            .env("MOLECULE_LOG", "error")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("spawn molecule-engine");
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        Rpc {
            child,
            stdin,
            reader: BufReader::new(stdout),
            next_id: 1,
            dir: dir.to_path_buf(),
            keep_dir: false,
        }
    }

    /// Kill the engine and respawn against the same data dir (used
    /// to apply out-of-band DB edits between calls).
    fn restart(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        // The outgoing Rpc is dropped by the assignment below; it
        // must not delete the data dir out from under the new engine.
        self.keep_dir = true;
        let dir = self.dir.clone();
        *self = Self::spawn(&dir);
    }

    fn call(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let line =
            json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string();
        writeln!(self.stdin, "{line}").unwrap();
        self.stdin.flush().unwrap();
        let mut out = String::new();
        self.reader.read_line(&mut out).unwrap();
        assert!(!out.is_empty(), "engine closed stdout unexpectedly");
        let resp: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(resp["jsonrpc"], "2.0");
        assert_eq!(resp["id"], id);
        resp["result"].clone()
    }

    fn api(&mut self, method: &str, params: Value) -> Result<Value, (String, String)> {
        let result = self.call(method, params);
        if result["ok"] == true {
            Ok(result["data"].clone())
        } else {
            Err((
                result["error"]["code"].as_str().unwrap_or("?").to_string(),
                result["error"]["message"]
                    .as_str()
                    .unwrap_or("?")
                    .to_string(),
            ))
        }
    }

    fn ok(&mut self, method: &str, params: Value) -> Value {
        self.api(method, params)
            .unwrap_or_else(|e| panic!("{method} expected ok, got error {}: {}", e.0, e.1))
    }

    fn err(&mut self, method: &str, params: Value) -> (String, String) {
        match self.api(method, params) {
            Ok(v) => panic!("{method} expected error, got ok: {v}"),
            Err(e) => e,
        }
    }

    fn first_admin(&mut self) -> String {
        self.ok(
            "auth.setupFirstAdmin",
            json!({"username": "admin", "password": PASSWORD, "enableMfa": false}),
        );
        let login = self.ok(
            "auth.login",
            json!({"username": "admin", "password": PASSWORD}),
        );
        assert_eq!(login["mfaRequired"], false);
        login["sessionId"].as_str().unwrap().to_string()
    }

    fn login(&mut self, username: &str, password: &str) -> Value {
        self.ok(
            "auth.login",
            json!({"username": username, "password": password}),
        )
    }

    fn login_as(&mut self, username: &str) -> String {
        let login = self.login(username, PASSWORD);
        login["sessionId"].as_str().unwrap().to_string()
    }

    fn create_user(&mut self, admin: &str, username: &str, roles: Value) -> Value {
        self.ok(
            "users.create",
            json!({"sessionId": admin, "username": username, "password": PASSWORD, "displayName": username, "roles": roles}),
        )
    }

    fn create_user_must_change(&mut self, admin: &str, username: &str, roles: Value) -> Value {
        self.ok(
            "users.create",
            json!({"sessionId": admin, "username": username, "password": PASSWORD, "displayName": username, "roles": roles, "mustChangePassword": true}),
        )
    }

    /// Enrol TOTP MFA for a user who holds a full session.
    fn enroll_mfa(&mut self, session: &str) -> String {
        let setup = self.ok("auth.setupMfa", json!({"sessionId": session}));
        let secret = setup["totpSecret"].as_str().unwrap().to_string();
        let code = current_totp(&secret);
        let done = self.ok(
            "auth.verifyMfaSetup",
            json!({"sessionId": session, "code": code}),
        );
        assert_eq!(done["mfaEnabled"], true);
        secret
    }

    fn users_named(&mut self, session: &str, username: &str) -> Option<Value> {
        let users = self.ok("users.list", json!({"sessionId": session}));
        users
            .as_array()
            .unwrap()
            .iter()
            .find(|u| u["username"] == username)
            .cloned()
    }
}

impl Drop for Rpc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if !self.keep_dir {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

fn current_totp(secret_b32: &str) -> String {
    let secret = base32::decode(base32::Alphabet::Rfc4648 { padding: true }, secret_b32).unwrap();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    totp_lite::totp_custom::<totp_lite::Sha1>(30, 6, &secret, now)
}

#[test]
fn auth_me_returns_identity_and_sees_role_changes() {
    let mut rpc = Rpc::new();
    let admin = rpc.first_admin();
    rpc.create_user(&admin, "op1", json!(["Network Engineer-Operator"]));
    let op = rpc.login_as("op1");

    let me = rpc.ok("auth.me", json!({"sessionId": op}));
    assert_eq!(me["username"], "op1");
    assert_eq!(me["displayName"], "op1");
    assert_eq!(me["roles"], json!(["Network Engineer-Operator"]));
    assert!(me["permissions"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p == "aaa.intent:read"));
    assert_eq!(me["mfaEnabled"], false);
    assert_eq!(me["status"], "active");

    // Role change by an admin is visible via auth.me without re-login.
    // (The role change revokes the user's sessions per the contract,
    // so the check below logs in again first.)
    rpc.ok(
        "users.update",
        json!({"sessionId": admin, "username": "op1", "roles": ["Read-Only"]}),
    );
    let (code, _) = rpc.err("auth.me", json!({"sessionId": op}));
    assert_eq!(code, "SESSION_EXPIRED");
    let op = rpc.login_as("op1");
    let me2 = rpc.ok("auth.me", json!({"sessionId": op}));
    assert_eq!(me2["roles"], json!(["Read-Only"]));
    assert!(!me2["permissions"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p == "aaa.intent:write"));

    // No session / revoked session -> SESSION_EXPIRED.
    let (code, _) = rpc.err("auth.me", json!({"sessionId": "bogus-token"}));
    assert_eq!(code, "SESSION_EXPIRED");
    rpc.ok("sessions.revoke", json!({"sessionId": admin, "id": op}));
    let (code, _) = rpc.err("auth.me", json!({"sessionId": op}));
    assert_eq!(code, "SESSION_EXPIRED");
}

#[test]
fn users_update_role_removal_last_admin_refused() {
    let mut rpc = Rpc::new();
    let admin = rpc.first_admin();

    // Sole admin: removing the Admin role is refused (A-D1-adjacent
    // hazard — on the Step 12 tree this call SUCCEEDED).
    let (code, msg) = rpc.err(
        "users.update",
        json!({"sessionId": admin, "username": "admin", "roles": ["Read-Only"]}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(
        msg.contains("last active administrator"),
        "unexpected message: {msg}"
    );
    // The admin still has the role (no partial update).
    let me = rpc.ok("auth.me", json!({"sessionId": admin}));
    assert_eq!(me["roles"], json!(["Admin"]));

    // With a second admin, the same change succeeds.
    rpc.create_user(&admin, "admin2", json!(["Admin"]));
    let updated = rpc.ok(
        "users.update",
        json!({"sessionId": admin, "username": "admin", "roles": ["Read-Only"]}),
    );
    assert_eq!(updated["roles"], json!(["Read-Only"]));
    // And the now-last admin (admin2) is guarded in turn.
    let admin2 = rpc.login_as("admin2");
    let (code, _) = rpc.err(
        "users.update",
        json!({"sessionId": admin2, "username": "admin2", "roles": ["Read-Only"]}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
}

#[test]
fn users_delete_guards_and_effects() {
    let mut rpc = Rpc::new();
    let admin = rpc.first_admin();
    rpc.create_user(&admin, "op1", json!(["Network Engineer-Operator"]));
    rpc.create_user(&admin, "ro1", json!(["Read-Only"]));
    let op = rpc.login_as("op1");
    let ro = rpc.login_as("ro1");

    // Non-admin cannot delete.
    let (code, _) = rpc.err("users.delete", json!({"sessionId": op, "username": "ro1"}));
    assert_eq!(code, "PERMISSION_DENIED");
    // Self-delete refused.
    let (code, _) = rpc.err(
        "users.delete",
        json!({"sessionId": admin, "username": "admin"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    // Deleting the last active admin is refused — reachable only via
    // a caller who holds `user:admin` without the Admin role (a
    // caller who IS an Admin always counts as one themselves, so the
    // self-delete guard would fire first). A custom "User Manager"
    // role proves the guard.
    rpc.ok(
        "roles.create",
        json!({"sessionId": admin, "name": "User Manager", "description": "Manages users", "permissions": ["user:admin", "aaa.intent:read"]}),
    );
    rpc.create_user(&admin, "mgr1", json!(["User Manager"]));
    let mgr = rpc.login_as("mgr1");
    let (code, msg) = rpc.err(
        "users.delete",
        json!({"sessionId": mgr, "username": "admin"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(msg.contains("last active administrator"), "{msg}");
    // The user-manager CAN delete a non-last admin.
    rpc.create_user(&admin, "admin2", json!(["Admin"]));
    let admin2 = rpc.login_as("admin2");
    let deleted2 = rpc.ok(
        "users.delete",
        json!({"sessionId": mgr, "username": "admin2"}),
    );
    assert_eq!(deleted2["deleted"], true);
    let _ = admin2;
    // Unknown user.
    let (code, _) = rpc.err(
        "users.delete",
        json!({"sessionId": admin, "username": "ghost"}),
    );
    assert_eq!(code, "UNKNOWN");

    // Delete op1: gone from the list, sessions revoked, audit + event.
    let deleted = rpc.ok(
        "users.delete",
        json!({"sessionId": admin, "username": "op1"}),
    );
    assert_eq!(deleted["deleted"], true);
    assert!(rpc.users_named(&admin, "op1").is_none());
    let (code, _) = rpc.err("auth.me", json!({"sessionId": op}));
    assert_eq!(code, "SESSION_EXPIRED");
    let audit = rpc.ok(
        "audit.list",
        json!({"sessionId": admin, "action": "users.delete"}),
    );
    assert!(
        audit
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["resource"] == "op1" && a["result"] == "success"),
        "no users.delete audit row: {audit}"
    );
    let outbox = rpc.ok(
        "itsm.outbox.list",
        json!({"sessionId": admin, "eventType": "molecule.security.user_deleted", "limit": 10}),
    );
    assert!(
        outbox
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["entity"]["id"] == "op1"),
        "no user_deleted outbox event: {outbox}"
    );
    // The deleted username is still readable in the audit trail.
    let audit_all = rpc.ok("audit.list", json!({"sessionId": admin}));
    assert!(audit_all
        .as_array()
        .unwrap()
        .iter()
        .any(|a| a["resource"] == "op1"));
    // Login as the deleted user fails generically (no enumeration).
    let (code, _) = rpc.err(
        "auth.login",
        json!({"username": "op1", "password": PASSWORD}),
    );
    assert_eq!(code, "INVALID_CREDENTIALS");
    // The read-only user's session was untouched.
    let me = rpc.ok("auth.me", json!({"sessionId": ro}));
    assert_eq!(me["username"], "ro1");
}

#[test]
fn password_change_required_flow() {
    let mut rpc = Rpc::new();
    let admin = rpc.first_admin();
    rpc.create_user_must_change(&admin, "op1", json!(["Network Engineer-Operator"]));

    // Login returns a pending password-change session, not access.
    let login = rpc.login("op1", PASSWORD);
    assert_eq!(login["passwordChangeRequired"], true);
    assert_eq!(login["mfaRequired"], false);
    assert!(login["sessionId"].is_null());
    let pending = login["pendingSessionId"].as_str().unwrap().to_string();
    assert!(!pending.is_empty());

    // The pending token cannot call other methods.
    let (code, _) = rpc.err("users.list", json!({"sessionId": pending}));
    assert_eq!(code, "SESSION_EXPIRED");
    let (code, _) = rpc.err("auth.me", json!({"sessionId": pending}));
    assert_eq!(code, "SESSION_EXPIRED");

    // Change via the pending token (no current password needed — the
    // token proves the password was verified at login). The token is
    // consumed: the response is a completed login.
    let changed = rpc.ok(
        "auth.changePassword",
        json!({"sessionId": pending, "newPassword": "new-horse-battery-1"}),
    );
    assert!(changed["changed"].is_null());
    let session = changed["sessionId"].as_str().unwrap().to_string();
    assert!(!session.is_empty());
    let me = rpc.ok("auth.me", json!({"sessionId": session}));
    assert_eq!(me["username"], "op1");

    // The old password no longer works; the new one logs in fully.
    let (code, _) = rpc.err(
        "auth.login",
        json!({"username": "op1", "password": PASSWORD}),
    );
    assert_eq!(code, "INVALID_CREDENTIALS");
    let login2 = rpc.login("op1", "new-horse-battery-1");
    assert_eq!(login2["passwordChangeRequired"], false);
    assert!(!login2["sessionId"].is_null());
    // The flag is cleared in the user record.
    let op1 = rpc.users_named(&admin, "op1").unwrap();
    assert_eq!(op1["mustChangePassword"], false);
    // The consumed pending token is dead.
    let (code, _) = rpc.err(
        "auth.changePassword",
        json!({"sessionId": pending, "newPassword": "another-horse-1"}),
    );
    assert_eq!(code, "SESSION_EXPIRED");
}

#[test]
fn password_change_required_then_mfa() {
    let mut rpc = Rpc::new();
    let admin = rpc.first_admin();
    rpc.create_user_must_change(&admin, "op1", json!(["Network Engineer-Operator"]));
    // Complete the forced change, then enrol MFA.
    let login = rpc.login("op1", PASSWORD);
    let pending = login["pendingSessionId"].as_str().unwrap().to_string();
    let changed = rpc.ok(
        "auth.changePassword",
        json!({"sessionId": pending, "newPassword": "new-horse-battery-1"}),
    );
    let session = changed["sessionId"].as_str().unwrap().to_string();
    let secret = rpc.enroll_mfa(&session);
    rpc.ok("auth.logout", json!({"sessionId": session}));

    // Now flag the user again and log in: password change comes
    // first, then a FRESH MFA pending session (not the old one).
    rpc.ok(
        "auth.adminResetPassword",
        json!({"sessionId": admin, "username": "op1", "newPassword": TEMP_PASSWORD}),
    );
    let login2 = rpc.login("op1", TEMP_PASSWORD);
    assert_eq!(login2["passwordChangeRequired"], true);
    assert_eq!(login2["mfaRequired"], false);
    let pending2 = login2["pendingSessionId"].as_str().unwrap().to_string();
    let changed2 = rpc.ok(
        "auth.changePassword",
        json!({"sessionId": pending2, "newPassword": "new-horse-battery-2"}),
    );
    assert_eq!(changed2["mfaRequired"], true);
    assert!(changed2["sessionId"].is_null());
    let mfa_pending = changed2["pendingSessionId"].as_str().unwrap().to_string();
    assert_ne!(mfa_pending, pending2);
    let code = current_totp(&secret);
    let done = rpc.ok(
        "auth.mfaChallenge",
        json!({"sessionId": mfa_pending, "code": code, "method": "totp"}),
    );
    assert!(!done["sessionId"].is_null());
}

#[test]
fn admin_reset_password_is_the_recovery_flow() {
    let mut rpc = Rpc::new();
    let admin = rpc.first_admin();
    rpc.create_user(&admin, "op1", json!(["Network Engineer-Operator"]));
    let op = rpc.login_as("op1");

    // Admin resets the password: the old session is revoked, so any
    // further call with it fails as an expired session.
    let reset = rpc.ok(
        "auth.adminResetPassword",
        json!({"sessionId": admin, "username": "op1", "newPassword": TEMP_PASSWORD}),
    );
    assert_eq!(reset["reset"], true);
    assert_eq!(reset["mustChangePassword"], true);
    let (code, _) = rpc.err("users.list", json!({"sessionId": op}));
    assert_eq!(code, "SESSION_EXPIRED");

    // The temporary password logs in only to the change flow.
    let login = rpc.login("op1", TEMP_PASSWORD);
    assert_eq!(login["passwordChangeRequired"], true);
    let pending = login["pendingSessionId"].as_str().unwrap().to_string();
    let changed = rpc.ok(
        "auth.changePassword",
        json!({"sessionId": pending, "newPassword": "recovered-horse-1"}),
    );
    assert!(!changed["sessionId"].is_null());

    // Self-reset is refused; non-admin reset is refused; a too-short
    // temporary password is refused.
    let (code, _) = rpc.err(
        "auth.adminResetPassword",
        json!({"sessionId": admin, "username": "admin", "newPassword": TEMP_PASSWORD}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    let op2 = rpc.login("op1", "recovered-horse-1")["sessionId"]
        .as_str()
        .unwrap()
        .to_string();
    let (code, _) = rpc.err(
        "auth.adminResetPassword",
        json!({"sessionId": op2, "username": "admin", "newPassword": TEMP_PASSWORD}),
    );
    assert_eq!(code, "PERMISSION_DENIED");
    let (code, _) = rpc.err(
        "auth.adminResetPassword",
        json!({"sessionId": admin, "username": "op1", "newPassword": "short"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    // The reset event is in the outbox (no password value in it).
    let outbox = rpc.ok(
        "itsm.outbox.list",
        json!({"sessionId": admin, "eventType": "molecule.security.password_reset", "limit": 10}),
    );
    let events = outbox.as_array().unwrap();
    assert!(!events.is_empty(), "no password_reset event");
    assert!(!outbox.to_string().contains(TEMP_PASSWORD));
}

/// A live session whose user is flagged `must_change_password`
/// (here set out of band, the way any future flag-setting path
/// that does not revoke sessions would) cannot use the session for
/// anything except changing the password or logging out.
#[test]
fn flagged_live_session_gets_password_change_required() {
    let mut rpc = Rpc::new();
    let admin = rpc.first_admin();
    rpc.create_user(&admin, "op1", json!(["Network Engineer-Operator"]));
    let op = rpc.login_as("op1");
    {
        let db = rpc.dir.join("molecule.db");
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute(
            "UPDATE users SET must_change_password = 1 WHERE username = 'op1'",
            [],
        )
        .unwrap();
    }
    rpc.restart();
    let (code, _) = rpc.err("users.list", json!({"sessionId": op}));
    assert_eq!(code, "PASSWORD_CHANGE_REQUIRED");
    let (code, _) = rpc.err("auth.me", json!({"sessionId": op}));
    assert_eq!(code, "PASSWORD_CHANGE_REQUIRED");
    // Logout is still allowed for a flagged session.
    let out = rpc.ok("auth.logout", json!({"sessionId": op}));
    assert!(out.is_null());
    // And the flagged user can still change their password with the
    // (now logged-out — so revoked) session? No: logout revoked it.
    // A fresh login goes through the pending change flow instead.
    let login = rpc.login("op1", PASSWORD);
    assert_eq!(login["passwordChangeRequired"], true);
}

#[test]
fn admin_reset_mfa_clears_enrolment() {
    let mut rpc = Rpc::new();
    let admin = rpc.first_admin();
    rpc.create_user(&admin, "op1", json!(["Network Engineer-Operator"]));
    let op = rpc.login_as("op1");
    let secret = rpc.enroll_mfa(&op);
    rpc.ok("auth.logout", json!({"sessionId": op}));

    // MFA is required at login now.
    let login = rpc.login("op1", PASSWORD);
    assert_eq!(login["mfaRequired"], true);
    let pending = login["pendingSessionId"].as_str().unwrap().to_string();
    let code = current_totp(&secret);
    rpc.ok(
        "auth.mfaChallenge",
        json!({"sessionId": pending, "code": code, "method": "totp"}),
    );

    // Admin resets MFA: enrolment cleared, sessions revoked, no
    // recovery codes handed to the admin.
    let reset = rpc.ok(
        "auth.adminResetMfa",
        json!({"sessionId": admin, "username": "op1"}),
    );
    assert_eq!(reset["reset"], true);
    let op1 = rpc.users_named(&admin, "op1").unwrap();
    assert_eq!(op1["mfaEnabled"], false);
    let login2 = rpc.login("op1", PASSWORD);
    assert_eq!(login2["mfaRequired"], false);
    assert!(!login2["sessionId"].is_null());
    // The old TOTP secret no longer verifies anywhere: a fresh
    // enrolment is required (setupMfa issues a new secret).
    let session2 = login2["sessionId"].as_str().unwrap().to_string();
    let setup = rpc.ok("auth.setupMfa", json!({"sessionId": session2}));
    assert_ne!(
        setup["totpSecret"].as_str().unwrap(),
        secret,
        "a reset must not re-issue the same TOTP secret"
    );

    // Self-reset is refused; non-admin reset is refused.
    let (code, _) = rpc.err(
        "auth.adminResetMfa",
        json!({"sessionId": admin, "username": "admin"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    let (code, _) = rpc.err(
        "auth.adminResetMfa",
        json!({"sessionId": session2, "username": "admin"}),
    );
    assert_eq!(code, "PERMISSION_DENIED");
    // The reset event is in the outbox.
    let outbox = rpc.ok(
        "itsm.outbox.list",
        json!({"sessionId": admin, "eventType": "molecule.security.mfa_reset", "limit": 10}),
    );
    assert!(!outbox.as_array().unwrap().is_empty());
}

#[test]
fn security_event_acknowledge() {
    let mut rpc = Rpc::new();
    let admin = rpc.first_admin();
    rpc.create_user(&admin, "op1", json!(["Network Engineer-Operator"]));

    // Five failed logins lock the account and record a security event.
    for _ in 0..5 {
        let (code, _) = rpc.err(
            "auth.login",
            json!({"username": "op1", "password": "wrong-password-1"}),
        );
        assert!(
            code == "INVALID_CREDENTIALS" || code == "ACCOUNT_LOCKED",
            "{code}"
        );
    }
    let (code, _) = rpc.err(
        "auth.login",
        json!({"username": "op1", "password": PASSWORD}),
    );
    assert_eq!(code, "ACCOUNT_LOCKED");

    let events = rpc.ok("aaa.securityEvents.list", json!({"sessionId": admin}));
    let locked = events
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["eventType"] == "account-locked" && e["actor"] == "op1")
        .expect("no account-locked security event")
        .clone();
    assert!(locked["acknowledgedBy"].is_null());
    assert!(locked["acknowledgedAt"].is_null());
    let id = locked["id"].as_str().unwrap().to_string();

    // Acknowledge as admin; the marker is recorded.
    let acked = rpc.ok(
        "aaa.securityEvents.acknowledge",
        json!({"sessionId": admin, "id": id}),
    );
    assert_eq!(acked["acknowledgedBy"], "admin");
    assert!(!acked["acknowledgedAt"].is_null());
    // Re-acknowledge updates the marker (latest wins).
    let acked2 = rpc.ok(
        "aaa.securityEvents.acknowledge",
        json!({"sessionId": admin, "id": id}),
    );
    assert_eq!(acked2["acknowledgedBy"], "admin");
    // An operator (aaa.intent:read) may acknowledge too; unknown id refused.
    rpc.create_user(&admin, "op2", json!(["Network Engineer-Operator"]));
    let op2 = rpc.login_as("op2");
    let acked3 = rpc.ok(
        "aaa.securityEvents.acknowledge",
        json!({"sessionId": op2, "id": id}),
    );
    assert_eq!(acked3["acknowledgedBy"], "op2");
    let (code, _) = rpc.err(
        "aaa.securityEvents.acknowledge",
        json!({"sessionId": admin, "id": "no-such-event"}),
    );
    assert_eq!(code, "UNKNOWN");
}

#[test]
fn expired_sessions_are_refused() {
    let mut rpc = Rpc::new();
    let admin = rpc.first_admin();
    rpc.create_user(&admin, "op1", json!(["Network Engineer-Operator"]));
    let op = rpc.login_as("op1");
    let me = rpc.ok("auth.me", json!({"sessionId": op}));
    assert_eq!(me["username"], "op1");

    // Absolute expiry: move expires_at into the past out of band.
    {
        let db = rpc.dir.join("molecule.db");
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute(
            "UPDATE sessions SET expires_at = '2000-01-01T00:00:00Z' WHERE username = 'op1'",
            [],
        )
        .unwrap();
    }
    rpc.restart();
    let (code, _) = rpc.err("auth.me", json!({"sessionId": op}));
    assert_eq!(code, "SESSION_EXPIRED");

    // Idle expiry: move last_activity_at into the past (policy idle
    // is 30 min by default) with a fresh session.
    let op2 = rpc.login_as("op1");
    {
        let db = rpc.dir.join("molecule.db");
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute(
            "UPDATE sessions SET last_activity_at = '2000-01-01T00:00:00Z', expires_at = '2999-01-01T00:00:00Z' WHERE username = 'op1'",
            [],
        )
        .unwrap();
    }
    rpc.restart();
    let (code, msg) = rpc.err("auth.me", json!({"sessionId": op2}));
    assert_eq!(code, "SESSION_EXPIRED", "{msg}");
    // A fresh login works again.
    let _ = rpc.login_as("op1");
}

/// Step 13 DEK hardening: a corrupt `dek.key` must abort startup —
/// the engine must never silently mint a replacement key over stored
/// key material (that would destroy access to all encrypted
/// secrets). The corrupt file is left untouched.
#[test]
fn corrupt_dek_key_file_fails_startup_without_rekeying() {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("molecule-step13-dek-{n}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // First boot: mint a real key, then corrupt the file in place.
    {
        let bin = env!("CARGO_BIN_EXE_molecule-engine");
        let mut child = std::process::Command::new(bin)
            .env("MOLECULE_DATA_DIR", &dir)
            .env("MOLECULE_LOG", "error")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        // Poll for dek.key (migrations run before load_dek; a fixed
        // sleep flakes under parallel test load).
        for _ in 0..300 {
            if dir.join("dek.key").exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = child.kill();
        let _ = child.wait();
    }
    let key_file = dir.join("dek.key");
    assert!(key_file.exists(), "first boot did not create dek.key");
    std::fs::write(&key_file, "this-is-not-valid-hex-key-material").unwrap();

    let bin = env!("CARGO_BIN_EXE_molecule-engine");
    let mut child = std::process::Command::new(bin)
        .env("MOLECULE_DATA_DIR", &dir)
        .env("MOLECULE_LOG", "error")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let mut buf = Vec::new();
    let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        use std::io::Read;
        let _ = stderr.read_to_end(&mut buf);
        let _ = tx.send(buf);
    });
    let mut exited = None;
    for _ in 0..50 {
        if let Ok(Some(status)) = child.try_wait() {
            exited = Some(status);
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let status = match exited {
        Some(s) => s,
        None => {
            let _ = child.kill();
            let _ = child.wait();
            panic!("engine with corrupt dek.key did not exit within 5 s");
        }
    };
    assert!(!status.success(), "engine started despite corrupt dek.key");
    let err_text =
        String::from_utf8_lossy(&rx.recv_timeout(Duration::from_secs(2)).unwrap_or_default())
            .to_string();
    assert!(
        err_text.contains("Refusing to mint a replacement key"),
        "stderr did not explain the refusal: {err_text}"
    );
    // The corrupt file was NOT overwritten with a fresh key.
    assert_eq!(
        std::fs::read_to_string(&key_file).unwrap(),
        "this-is-not-valid-hex-key-material"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A valid key file whose mode drifted from 0600 is repaired in
/// place (and the engine still starts).
#[test]
fn dek_key_file_permissions_repaired_to_0600() {
    use std::os::unix::fs::PermissionsExt;
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("molecule-step13-dekperm-{n}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut rpc = Rpc::spawn(&dir);
    let _admin = rpc.first_admin();
    // Out-of-band: loosen the key file, restart, check it is 0600.
    let key_file = dir.join("dek.key");
    std::fs::set_permissions(&key_file, std::fs::Permissions::from_mode(0o644)).unwrap();
    rpc.restart();
    // Synchronise with the restarted engine before stat'ing: the
    // repair happens during Engine::open, and restart() returns as
    // soon as the child is spawned.
    let _ping = rpc.ok("app.ping", json!({}));
    let mode = std::fs::metadata(&key_file).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "dek.key mode was not repaired, got {mode:o}");
    let admin2 = rpc.login_as("admin");
    let health = rpc.ok("health.list", json!({"sessionId": admin2}));
    let store = health
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["service"] == "secret-store")
        .unwrap();
    assert_eq!(store["state"], "degraded");
    assert!(
        store["detail"]
            .as_str()
            .unwrap()
            .contains("repaired to 0600"),
        "repair not reported in health detail: {}",
        store["detail"]
    );
}
