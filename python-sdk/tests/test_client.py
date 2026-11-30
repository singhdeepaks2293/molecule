"""Tests for the Molecule SDK against the fake in-process engine.

Run:  python3 -m unittest discover -s tests -v   (from python-sdk/)
pytest is NOT installed in this sandbox, so stdlib unittest is the
test runner (see README.md). These tests exercise the SDK only — the
fake engine (tests/fake_engine.py) is a test double, not the real
Rust engine; the real-engine smoke test lives in
test_smoke_real_engine.py and is skipped unless the engine is present.
"""

from __future__ import annotations

import os
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from molecule_sdk import MoleculeClient, validate_aaa_intent  # noqa: E402
from molecule_sdk.errors import (  # noqa: E402
    InvalidCredentialsError,
    MfaInvalidError,
    PermissionDeniedError,
    TransportError,
    ValidationError,
)

FAKE_ENGINE = [sys.executable, str(Path(__file__).parent / "fake_engine.py")]
PASSWORD = "correct horse battery staple"


def make_client(**kwargs):
    return MoleculeClient(command=FAKE_ENGINE, **kwargs)


class TestTransportAndStatus(unittest.TestCase):
    def test_ping_and_status(self):
        with make_client() as client:
            self.assertTrue(client.ping())
            status = client.app_status()
            self.assertTrue(status.backend_available)
            self.assertEqual(status.api_version, "1")
            self.assertFalse(status.first_admin_required)

    def test_unknown_method_raises(self):
        with make_client() as client:
            with self.assertRaises(Exception) as ctx:
                client._call("no.such.method")
            self.assertIn("32601", str(ctx.exception))

    def test_missing_binary_raises_transport_error(self):
        client = MoleculeClient(engine_path="/nonexistent/molecule-engine")
        with self.assertRaises(TransportError):
            client.start()
        client.close()

    def test_context_manager_shuts_engine_down(self):
        client = make_client()
        with client:
            self.assertTrue(client.is_running)
        self.assertFalse(client.is_running)


class TestAuthFlow(unittest.TestCase):
    def test_login_no_mfa(self):
        with make_client() as client:
            login = client.login("admin", PASSWORD)
            self.assertTrue(login.is_complete)
            self.assertEqual(login.session_id, "sess-admin")
            self.assertFalse(login.mfa_required)

    def test_login_wrong_password_generic_error(self):
        with make_client() as client:
            with self.assertRaises(InvalidCredentialsError):
                client.login("admin", "wrong")
            # Unknown user gets the SAME error (no enumeration leak).
            with self.assertRaises(InvalidCredentialsError):
                client.login("nobody", "wrong")

    def test_login_mfa_then_challenge(self):
        with make_client() as client:
            login = client.login("mfa-user", PASSWORD)
            self.assertFalse(login.is_complete)
            self.assertTrue(login.mfa_required)
            self.assertEqual(login.pending_session_id, "pending-mfa-user")
            completed = client.mfa_challenge(login.pending_session_id, "123456")
            self.assertTrue(completed.is_complete)
            self.assertEqual(completed.session_id, "sess-mfa-user")

    def test_mfa_challenge_wrong_code(self):
        with make_client() as client:
            login = client.login("mfa-user", PASSWORD)
            with self.assertRaises(MfaInvalidError):
                client.mfa_challenge(login.pending_session_id, "000000")

    def test_mfa_challenge_empty_pending_id_rejected_locally(self):
        with make_client() as client:
            with self.assertRaises(ValueError):
                client.mfa_challenge("", "123456")

    def test_setup_first_admin_returns_recovery_codes_once(self):
        with make_client() as client:
            resp = client.setup_first_admin("admin", PASSWORD)
            self.assertEqual(resp.username, "admin")
            self.assertEqual(len(resp.recovery_codes), 2)

    def test_logout(self):
        with make_client() as client:
            login = client.login("admin", PASSWORD)
            client.logout(login.session_id or "")
            # Session id is required, never empty.
            with self.assertRaises(ValueError):
                client.logout("")


class TestReadSurface(unittest.TestCase):
    def setUp(self):
        self.client = make_client()
        self.client.start()
        self.session = self.client.login("admin", PASSWORD).session_id or ""

    def tearDown(self):
        self.client.close()

    def test_list_users_and_get_user(self):
        users = self.client.list_users(self.session)
        self.assertEqual(len(users), 2)
        admin = self.client.get_user(self.session, "admin")
        self.assertIsNotNone(admin)
        self.assertEqual(admin.username, "admin")
        self.assertIsNone(self.client.get_user(self.session, "ghost"))

    def test_list_sessions_health_audit(self):
        self.assertEqual(len(self.client.list_sessions(self.session)), 1)
        health = self.client.list_health(self.session)
        by_service = {h.service: h for h in health}
        # Fake reports the key-file fallback honestly as degraded.
        self.assertEqual(by_service["secrets"].state, "degraded")
        audit = self.client.list_audit(self.session)
        self.assertEqual(audit[0].action, "auth.login")
        self.assertTrue(self.client.verify_audit_chain(self.session))

    def test_audit_permission_denied_is_typed(self):
        with self.assertRaises(PermissionDeniedError):
            self.client.list_audit("sess-denied")

    def test_policies(self):
        policy = self.client.get_auth_policy(self.session)
        self.assertEqual(policy.raw["lockoutThreshold"], 5)
        policies = self.client.list_aaa_policies(self.session)
        self.assertEqual(policies[0].name, "default-aaa")

    def test_approvals(self):
        approvals = self.client.list_approvals(self.session)
        self.assertEqual(approvals[0].state, "pending")
        created = self.client.request_approval(
            self.session,
            {"kind": "aaa", "action": "create-user", "target": "bob"},
            reason="onboarding",
        )
        self.assertEqual(created.state, "pending")

    def test_approval_rejects_malformed_intent_locally(self):
        with self.assertRaises(ValidationError):
            self.client.request_approval(
                self.session, {"kind": "aaa"}, reason="bad intent"
            )

    def test_tacacs_radius_read_surface(self):
        self.assertEqual(
            self.client.get_tacacs_config(self.session)["protocolServer"],
            "not-implemented",
        )
        self.assertEqual(len(self.client.list_tacacs_clients(self.session)), 1)
        self.assertEqual(len(self.client.list_tacacs_accounting(self.session)), 1)
        self.assertEqual(
            self.client.get_radius_config(self.session)["protocolServer"],
            "not-implemented",
        )
        self.assertEqual(len(self.client.list_radius_clients(self.session)), 1)
        self.assertEqual(len(self.client.list_radius_accounting(self.session)), 1)
        self.assertEqual(len(self.client.list_accounting(self.session)), 1)


class TestIntentValidation(unittest.TestCase):
    def test_valid_intent(self):
        result = validate_aaa_intent(
            {"kind": "aaa", "action": "create-user", "target": "bob"}
        )
        self.assertTrue(result.valid)
        self.assertEqual(result.errors, [])

    def test_missing_and_unknown_fields(self):
        result = validate_aaa_intent({"kind": "aaa", "bogus": 1})
        self.assertFalse(result.valid)
        self.assertIn("missing required field: 'action'", result.errors)
        self.assertIn("unknown field: 'bogus'", result.errors)
        with self.assertRaises(ValidationError):
            result.raise_if_invalid()

    def test_non_dict_rejected(self):
        self.assertFalse(validate_aaa_intent("not-a-dict").valid)


class TestNoSecretsInErrorsOrLogs(unittest.TestCase):
    def test_login_error_does_not_echo_password(self):
        with make_client() as client:
            try:
                client.login("admin", "super-secret-password")
            except InvalidCredentialsError as exc:
                self.assertNotIn("super-secret-password", str(exc))
            else:
                self.fail("expected InvalidCredentialsError")


if __name__ == "__main__":
    unittest.main()
