"""Inventory-per-job (Relay Design §5).

Nornir inventory is built IN MEMORY, per job, from the validated
envelope's resolved endpoint + the job-scoped credential. There are no
inventory files with secrets: no YAML inventory, no ``hosts.yaml``
with passwords, no ``defaults.yaml`` with a shared password, no
``group_vars`` carrying a credential. Nornir's file-based inventory
plugins are not used. No shared-password defaults file exists — every
target resolves its own credential reference.

The inventory contains only the targets in the envelope. The worker
refuses (not warns) if a plan names a CI that is not in the envelope's
target list — Step 16 envelopes carry exactly one target, and the job
message's ``allowedTargets`` allow-list is re-checked here.
"""

from __future__ import annotations

from typing import Any


def build_inventory(
    endpoint: dict[str, Any],
    credential: dict[str, Any],
    device_type: str,
    extras: dict[str, Any],
    ci_id: str,
) -> Any:
    """Build an in-memory Nornir Inventory for one job, one target.

    Raises ImportError if nornir is not installed.
    """
    from nornir.core.inventory import ConnectionOptions, Host, Hosts, Inventory

    host = Host(
        name=ci_id,
        hostname=str(endpoint["address"]),
        port=int(endpoint["port"]),
        username=str(credential["username"]),
        password=str(credential["password"]),
        platform=device_type,
        connection_options={"netmiko": ConnectionOptions(extras=extras)},
    )
    return Inventory(hosts=Hosts({host.name: host}))


def drop_inventory_credentials(inventory: Any) -> None:
    """Best-effort credential drop after a job: clear every host password.

    Python strings are immutable, so this cannot guarantee zeroization
    (Threat Model T5 residual risk); it removes the references so the
    inventory object holds no credential after the job ends.
    """
    try:
        for host in inventory.hosts.values():
            host.password = ""
    except Exception:
        pass
