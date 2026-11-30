"""Smoke test against the REAL molecule-engine binary.

Skipped unless BOTH hold:
1. ``rust/ENGINE_READY.md`` exists (the engine agent's signal that the
   engine builds, its tests pass, and it answers ``app.ping``), and
2. ``MOLECULE_ENGINE`` env var points at the engine binary
   (default: ``../rust/target/release/molecule-engine``).

Flow (temp data dir, cleaned up afterwards):
first-admin -> login -> list users -> audit list -> logout.
No other engine behaviour is asserted here; full engine behaviour is
the Rust agent's tests, not this SDK's.

Run:  MOLECULE_ENGINE=../rust/target/release/molecule-engine \
        python3 -m unittest tests.test_smoke_real_engine -v
"""

from __future__ import annotations

import os
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from molecule_sdk import MoleculeClient  # noqa: E402

ROOT = Path(__file__).resolve().parent.parent.parent
ENGINE_READY = ROOT / "rust" / "ENGINE_READY.md"
DEFAULT_ENGINE = ROOT / "rust" / "target" / "release" / "molecule-engine"


def _engine_path() -> Path | None:
    env = os.environ.get("MOLECULE_ENGINE")
    if env:
        return Path(env)
    if DEFAULT_ENGINE.exists():
        return DEFAULT_ENGINE
    return None


ENGINE = _engine_path()
ENGINE_READY_EXISTS = ENGINE_READY.exists()
SHOULD_RUN = ENGINE_READY_EXISTS and ENGINE is not None and ENGINE.exists()


@unittest.skipUnless(
    SHOULD_RUN,
    "skipped: rust/ENGINE_READY.md missing or engine binary not found "
    "(set MOLECULE_ENGINE to the binary path)",
)
class TestRealEngineSmoke(unittest.TestCase):
    def test_first_admin_login_list_users_audit(self):
        with tempfile.TemporaryDirectory(prefix="molecule-sdk-smoke-") as tmp:
            data_dir = Path(tmp) / "data"
            data_dir.mkdir()
            with MoleculeClient(
                engine_path=ENGINE, data_dir=data_dir
            ) as client:
                self.assertTrue(client.ping())
                status = client.app_status()
                self.assertTrue(status.first_admin_required)
                first = client.setup_first_admin(
                    "admin", "correct horse battery staple"
                )
                self.assertEqual(first.username, "admin")
                # Recovery codes are returned once; assert presence only,
                # never print or log them.
                self.assertTrue(len(first.recovery_codes) >= 1)
                login = client.login("admin", "correct horse battery staple")
                if login.mfa_required:
                    self.skipTest("first admin enabled MFA in this engine build")
                self.assertTrue(login.is_complete)
                session_id = login.session_id or ""
                users = client.list_users(session_id)
                self.assertEqual([u.username for u in users], ["admin"])
                audit = client.list_audit(session_id)
                self.assertTrue(any(e.action for e in audit))
                client.logout(session_id)


if __name__ == "__main__":
    unittest.main()
