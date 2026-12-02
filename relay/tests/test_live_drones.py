"""Live test: Drones virtual routers (Relay Design §13 stage (b)).

Proves the read-only capabilities against a real SSH server speaking
the vendor CLI — IOS-XE flavour first (SSH 2223). Requires the Drones
router build running locally (see ~/workspace/NetworkSandbox/router/).

SKIPPED unless MOLECULE_RELAY_LIVE_TESTS=1 AND the env below is set:
  MOLECULE_RELAY_DRONES_HOST     (default 127.0.0.1)
  MOLECULE_RELAY_DRONES_PORT     (default 2223)
  MOLECULE_RELAY_DRONES_USER     (required)
  MOLECULE_RELAY_DRONES_PASSWORD (required — env only, never committed)
  MOLECULE_RELAY_DRONES_HOSTKEY  (required, "<algorithm>:<fingerprint>")

Never runs by default. Never fakes a run.
"""

import os

import pytest

pytestmark = pytest.mark.skipif(
    os.environ.get("MOLECULE_RELAY_LIVE_TESTS") != "1",
    reason="live tests need MOLECULE_RELAY_LIVE_TESTS=1 (never run by default)",
)

from tests.helpers import live_job, require_live_env, run_live


def _drones_job(capability):
    require_live_env(
        "MOLECULE_RELAY_DRONES_USER",
        "MOLECULE_RELAY_DRONES_PASSWORD",
        "MOLECULE_RELAY_DRONES_HOSTKEY",
    )
    return live_job(
        os.environ.get("MOLECULE_RELAY_DRONES_HOST", "127.0.0.1"),
        os.environ.get("MOLECULE_RELAY_DRONES_PORT", "2223"),
        os.environ["MOLECULE_RELAY_DRONES_USER"],
        os.environ["MOLECULE_RELAY_DRONES_PASSWORD"],
        os.environ["MOLECULE_RELAY_DRONES_HOSTKEY"],
        capability,
    )


def test_live_drones_iosxe_config_fetch():
    run_live(_drones_job("config.fetch"))


def test_live_drones_iosxe_inventory_collect():
    result = run_live(_drones_job("inventory.collect"))
    facts = result["capabilityResults"][0]["details"]["facts"]
    assert facts.get("version"), "inventory.collect returned no version fact"
