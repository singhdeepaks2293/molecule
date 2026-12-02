"""Inventory-per-job tests (Relay Design §5).

The inventory is built in memory, per job, from the validated
envelope. No inventory files, no credential files, no shared-password
defaults. The credential is dropped when the job ends.
"""

import os
import tempfile

import pytest

nornir = pytest.importorskip("nornir")

from molecule_relay.inventory import build_inventory, drop_inventory_credentials


def _endpoint():
    return {"address": "10.0.0.10", "port": 22, "transport": "ssh", "platform": "ios-xe"}


def test_inventory_built_in_memory_with_one_host():
    inventory = build_inventory(
        _endpoint(),
        {"username": "netops", "password": "fake-password-123"},
        "cisco_ios",
        {"ssh_strict": True},
        "CI-100",
    )
    assert list(inventory.hosts.keys()) == ["CI-100"]
    host = inventory.hosts["CI-100"]
    assert host.hostname == "10.0.0.10"
    assert host.port == 22
    assert host.username == "netops"
    assert host.platform == "cisco_ios"


def test_inventory_build_writes_no_files():
    watch = tempfile.gettempdir()
    before = set(os.listdir(watch))
    build_inventory(
        _endpoint(),
        {"username": "netops", "password": "fake-password-123"},
        "cisco_ios",
        {},
        "CI-100",
    )
    after = set(os.listdir(watch))
    assert after == before, "inventory build created files: %s" % (after - before)


def test_credential_dropped_after_job():
    inventory = build_inventory(
        _endpoint(),
        {"username": "netops", "password": "fake-password-123"},
        "cisco_ios",
        {},
        "CI-100",
    )
    assert inventory.hosts["CI-100"].password == "fake-password-123"
    drop_inventory_credentials(inventory)
    assert inventory.hosts["CI-100"].password == ""
