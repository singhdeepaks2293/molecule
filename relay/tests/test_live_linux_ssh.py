"""Live test: Linux SSH host (Relay Design §13 stage (a)).

Proves the worker end to end (spawn, envelope, HMAC, Nornir/Netmiko
SSH session, result, evidence) with no device CLI involved.

SKIPPED unless MOLECULE_RELAY_LIVE_TESTS=1 AND the env below is set:
  MOLECULE_RELAY_LIVE_HOST     (required)
  MOLECULE_RELAY_LIVE_PORT     (default 22)
  MOLECULE_RELAY_LIVE_USER     (required)
  MOLECULE_RELAY_LIVE_PASSWORD (required — env only, never committed)
  MOLECULE_RELAY_LIVE_HOSTKEY  (required, "<algorithm>:<fingerprint>")

The Linux host must answer the IOS-XE read commands (``show
version`` etc.). In practice stage (a) runs against a Linux host
running a stub SSH responder that speaks the IOS-XE read surface.
A stock Linux shell will REJECT the commands and the test will fail
loudly (COMMAND_REJECTED) — that failure is honest, not a fake pass.

Never runs by default. Never fakes a run.
"""

import os

import pytest

pytestmark = pytest.mark.skipif(
    os.environ.get("MOLECULE_RELAY_LIVE_TESTS") != "1",
    reason="live tests need MOLECULE_RELAY_LIVE_TESTS=1 (never run by default)",
)

from tests.helpers import live_job, require_live_env, run_live


def test_live_linux_ssh_config_fetch():
    require_live_env(
        "MOLECULE_RELAY_LIVE_HOST",
        "MOLECULE_RELAY_LIVE_USER",
        "MOLECULE_RELAY_LIVE_PASSWORD",
        "MOLECULE_RELAY_LIVE_HOSTKEY",
    )
    job = live_job(
        os.environ["MOLECULE_RELAY_LIVE_HOST"],
        os.environ.get("MOLECULE_RELAY_LIVE_PORT", "22"),
        os.environ["MOLECULE_RELAY_LIVE_USER"],
        os.environ["MOLECULE_RELAY_LIVE_PASSWORD"],
        os.environ["MOLECULE_RELAY_LIVE_HOSTKEY"],
        "config.fetch",
    )
    run_live(job)
