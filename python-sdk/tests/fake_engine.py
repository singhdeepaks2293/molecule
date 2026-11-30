"""Fake molecule-engine for SDK tests ONLY.

Reads NDJSON JSON-RPC 2.0 on stdin, writes one JSON object per line on
stdout, wrapping every reply in the v1 ApiResult envelope
({apiVersion: "1", ok, data/error}) — the same shape the real engine
must produce per docs/phase-c-contract.md.

This is a test double, not a fake of the real engine's behaviour: it
implements a small canned subset (ping, status, first-admin, login +
MFA, logout, users, sessions, health, audit, policies, approvals,
TACACS+/RADIUS read surface) with fixed data, so SDK transport /
error-mapping / auth-flow logic can be tested without the Rust binary.
It performs no real authentication, hashing, or persistence, and must
never be shipped or mistaken for the engine.

Behaviour:
- login "admin" / "correct horse battery staple" -> session "sess-admin"
- login "mfa-user" / "correct horse battery staple" -> pending
  "pending-mfa-user", mfaRequired=True; mfaChallenge with code
  "123456" (totp) completes it -> session "sess-mfa-user"
- any other login -> INVALID_CREDENTIALS (generic, as the real engine)
- sessionId "sess-denied" -> PERMISSION_DENIED for audit.list
- unknown method -> JSON-RPC error -32601
- EOF on stdin -> clean exit 0
"""

from __future__ import annotations

import json
import sys


def ok(data, req_id):
    return {"jsonrpc": "2.0", "id": req_id,
            "result": {"apiVersion": "1", "ok": True, "data": data}}


def fail(code, message, req_id):
    return {"jsonrpc": "2.0", "id": req_id,
            "result": {"apiVersion": "1", "ok": False,
                       "error": {"code": code, "message": message}}}


def rpc_error(code, message, req_id):
    return {"jsonrpc": "2.0", "id": req_id,
            "error": {"code": code, "message": message}}


USERS = [
    {"username": "admin", "displayName": "Admin", "roles": ["Admin"],
     "status": "active", "mfaEnabled": False, "lastLoginAt": None,
     "createdAt": "2026-12-01T00:00:00Z"},
    {"username": "mfa-user", "displayName": "MFA User",
     "roles": ["Approver"], "status": "active", "mfaEnabled": True,
     "lastLoginAt": None, "createdAt": "2026-12-01T00:00:00Z"},
]

AUDIT = [
    {"id": "a1", "actor": "admin", "action": "auth.login",
     "resource": "session", "timestamp": "2026-12-01T01:00:00Z",
     "result": "success"},
]


def handle(method, params):
    if method == "app.ping":
        return ("ok", {"pong": True})
    if method == "app.getStatus":
        return ("ok", {"apiVersion": "1", "appVersion": "0.1.0-test",
                       "instanceId": "fake-instance",
                       "backendAvailable": True,
                       "firstAdminRequired": False, "designPreview": False})
    if method == "auth.setupFirstAdmin":
        return ("ok", {"username": params.get("username"),
                       "recoveryCodes": ["RC-1", "RC-2"]})
    if method == "auth.login":
        if params.get("username") == "admin" and params.get("password") == "correct horse battery staple":
            return ("ok", {"sessionId": "sess-admin", "username": "admin",
                           "displayName": "Admin", "roles": ["Admin"],
                           "permissions": ["user:admin"], "mfaRequired": False})
        if params.get("username") == "mfa-user" and params.get("password") == "correct horse battery staple":
            return ("ok", {"pendingSessionId": "pending-mfa-user",
                           "username": "mfa-user", "displayName": "MFA User",
                           "roles": ["Approver"], "permissions": ["change:approve"],
                           "mfaRequired": True})
        return ("fail", ("INVALID_CREDENTIALS", "Invalid username or password."))
    if method == "auth.mfaChallenge":
        if params.get("sessionId") == "pending-mfa-user" and params.get("code") == "123456":
            return ("ok", {"sessionId": "sess-mfa-user", "username": "mfa-user",
                           "displayName": "MFA User", "roles": ["Approver"],
                           "permissions": ["change:approve"], "mfaRequired": False})
        return ("fail", ("MFA_INVALID", "Invalid MFA code."))
    if method == "auth.logout":
        return ("ok", None)
    if method == "users.list":
        return ("ok", USERS)
    if method == "sessions.list":
        return ("ok", [{"id": "sess-admin", "username": "admin",
                        "createdAt": "2026-12-01T01:00:00Z",
                        "lastActivityAt": "2026-12-01T01:00:00Z",
                        "expiresAt": "2026-12-01T09:00:00Z",
                        "authMethod": "password", "mfaVerified": False,
                        "state": "active"}])
    if method == "health.list":
        return ("ok", [{"service": "aaa-engine", "state": "running",
                        "detail": "ok", "lastCheckedAt": "2026-12-01T01:00:00Z"},
                       {"service": "secrets", "state": "degraded",
                        "detail": "key-file fallback in use",
                        "lastCheckedAt": "2026-12-01T01:00:00Z"}])
    if method == "audit.list":
        if params.get("sessionId") == "sess-denied":
            return ("fail", ("PERMISSION_DENIED", "audit:read required."))
        return ("ok", AUDIT)
    if method == "audit.verifyChain":
        return ("ok", {"valid": True})
    if method == "policies.getAuth":
        return ("ok", {"passwordMinLength": 12, "lockoutThreshold": 5,
                       "lockoutMinutes": 15})
    if method == "aaa.policies.list":
        return ("ok", [{"id": "p1", "name": "default-aaa"}])
    if method == "aaa.approvals.list":
        return ("ok", [{"id": "ap1", "state": "pending"}])
    if method == "aaa.approvals.request":
        return ("ok", {"id": "ap-new", "state": "pending",
                       "intent": params.get("intent")})
    if method == "aaa.tacacs.getConfig":
        return ("ok", {"enabled": False, "protocolServer": "not-implemented"})
    if method == "aaa.tacacs.listClients":
        return ("ok", [{"id": "c1", "name": "switch-01", "address": "10.0.0.1"}])
    if method == "aaa.tacacs.listAccounting":
        return ("ok", [{"id": "t1", "user": "admin"}])
    if method == "aaa.radius.getConfig":
        return ("ok", {"enabled": False, "protocolServer": "not-implemented"})
    if method == "aaa.radius.listClients":
        return ("ok", [{"id": "r1", "name": "ap-01", "address": "10.0.0.2"}])
    if method == "aaa.radius.listAccounting":
        return ("ok", [{"id": "r1", "user": "admin"}])
    if method == "aaa.accounting.list":
        return ("ok", [{"id": "a1", "user": "admin"}])
    return ("rpc-error", (-32601, f"Method not found: {method}"))


def main():
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        try:
            req = json.loads(line)
        except json.JSONDecodeError:
            continue
        req_id = req.get("id")
        method = req.get("method", "")
        params = req.get("params") or {}
        kind, payload = handle(method, params)
        if kind == "ok":
            resp = ok(payload, req_id)
        elif kind == "fail":
            resp = fail(payload[0], payload[1], req_id)
        else:
            resp = rpc_error(payload[0], payload[1], req_id)
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()


if __name__ == "__main__":
    main()
