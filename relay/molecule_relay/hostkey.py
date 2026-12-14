"""Host-key verification (Relay Design §3.5 / Dependency Review §2.6).

Netmiko 4.8.0's default is ``AutoAddPolicy`` (accept any host key)
unless ``ssh_strict=True`` (``base_connection.py:457-461``) — that
default is NEVER acceptable for Molecule. The worker therefore:

1. Pre-checks the presented host key BEFORE auth, with a bare
   paramiko Transport (``start_client()`` performs the SSH handshake
   and key exchange WITHOUT authentication): ``get_remote_server_key()``
   returns the presented key; its algorithm and fingerprint must match
   the job message's ``expectedHostKey``. A mismatch NEVER reaches
   auth — the job fails per-target with code ``HOST_KEY_MISMATCH``.
2. Writes the VERIFIED key into a per-job known-hosts file (0700 dir,
   0600 file, deleted with the job) and passes it to Netmiko via
   ``ssh_strict=True`` + ``alt_host_keys=True`` +
   ``alt_key_file=<file>``. Netmiko's RejectPolicy then accepts the
   verified key (it IS in known hosts) and rejects any other key —
   defense in depth inside Netmiko's own connection path.

Fingerprint formats accepted for ``expectedHostKey.fingerprint``:
- MD5 hex, colon-separated (``aa:bb:cc:...``) — paramiko's
  ``key.get_fingerprint()`` (MD5), as printed by ``ssh-keygen -l -E md5``.
- ``SHA256:<base64>`` — OpenSSH default (``ssh-keygen -l``), computed
  over the key blob (``key.asbytes()``).
The ``algorithm`` must equal the presented key's type
(``ssh-rsa``, ``ssh-ed25519``, ``ecdsa-sha2-nistp256``, ...).
"""

from __future__ import annotations

import base64
import hashlib
import os
from typing import Any, Optional


class HostKeyMismatch(Exception):
    """The presented host key does not match the stored endpoint record."""


class HostKeyUnavailable(Exception):
    """The host-key check could not run (paramiko missing / unreachable)."""


def md5_fingerprint_hex(key: Any) -> str:
    """MD5 fingerprint as colon-separated hex (paramiko get_fingerprint)."""
    raw = key.get_fingerprint()
    return ":".join("%02x" % b for b in raw)


def sha256_fingerprint_b64(key: Any) -> str:
    """SHA-256 fingerprint as OpenSSH base64 (no padding)."""
    digest = hashlib.sha256(key.asbytes()).digest()
    return base64.b64encode(digest).decode("ascii").rstrip("=")


def fingerprint_matches(expected: str, key: Any) -> bool:
    """Compare an expected fingerprint (either format) against a presented key."""
    expected = (expected or "").strip()
    if not expected:
        return False
    if expected.upper().startswith("SHA256:"):
        presented = sha256_fingerprint_b64(key)
        # ssh-keygen prints no padding; accept a padded copy too.
        return _constant_time_compare(expected[7:].rstrip("="), presented)
    if expected.upper().startswith("MD5:"):
        expected = expected[4:]
    presented_md5 = md5_fingerprint_hex(key)
    return _constant_time_compare(expected.lower(), presented_md5.lower())


def _constant_time_compare(a: str, b: str) -> bool:
    import hmac as _hmac

    return _hmac.compare_digest(a, b)


def verify_presented_key(expected: dict[str, Any], key: Any) -> None:
    """Raise HostKeyMismatch unless the presented key matches expected.

    ``expected`` is the job message's ``expectedHostKey``:
    ``{"algorithm": ..., "fingerprint": ...}``.
    """
    # Any trusted match: the job may carry every trusted key for the
    # endpoint (rotation overlap / multiple algorithms) in
    # expected["trusted"]; the presented key must match ONE entry
    # exactly (algorithm + fingerprint). No match = mismatch.
    candidates = expected.get("trusted")
    if not isinstance(candidates, list) or not candidates:
        candidates = [expected]
    presented_algorithm = key.get_name()
    for cand in candidates:
        if not isinstance(cand, dict):
            continue
        algorithm = cand.get("algorithm")
        fingerprint = cand.get("fingerprint")
        if not isinstance(algorithm, str) or not isinstance(fingerprint, str):
            continue
        if presented_algorithm == algorithm and fingerprint_matches(fingerprint, key):
            return
    raise HostKeyMismatch(
        "host key mismatch: presented %s SHA256:%s matches no trusted key (%d trusted)"
        % (presented_algorithm, sha256_fingerprint_b64(key), len(candidates))
    )


def known_hosts_line(address: str, port: int, key: Any) -> str:
    """One OpenSSH known-hosts line for a verified key.

    Non-standard ports use the ``[host]:port`` form. The line is built
    from the key the Transport presented — never from job input.
    """
    hostport = "[%s]:%d" % (address, port) if port != 22 else address
    return "%s %s %s\n" % (hostport, key.get_name(), key.get_base64())


def precheck_host_key(
    address: str,
    port: int,
    expected: dict[str, Any],
    timeout_seconds: float = 15,
    work_dir: Optional[str] = None,
) -> str:
    """Verify the target's host key before auth; return a known-hosts file path.

    Opens a bare paramiko Transport (handshake only, no auth), checks
    the presented key against ``expected``, writes the verified key to
    a per-job known-hosts file (0600) in ``work_dir``, and returns its
    path for Netmiko's ``alt_key_file``. Raises HostKeyMismatch (never
    reaches auth) or HostKeyUnavailable (paramiko missing / transport
    error — the job fails, it is not retried without a check).
    """
    try:
        import paramiko
    except ImportError as exc:
        raise HostKeyUnavailable("paramiko is not installed: %s" % exc) from exc
    transport = None
    try:
        transport = paramiko.Transport((address, port))
        transport.start_client(timeout=timeout_seconds)
        key = transport.get_remote_server_key()
    except HostKeyMismatch:
        raise
    except Exception as exc:
        raise HostKeyUnavailable("host-key pre-check transport error: %s" % type(exc).__name__) from exc
    finally:
        if transport is not None:
            try:
                transport.close()
            except Exception:
                pass
    if key is None:
        raise HostKeyUnavailable("no host key presented")
    verify_presented_key(expected, key)
    if work_dir is None:
        raise HostKeyUnavailable("no work dir for the known-hosts file")
    path = os.path.join(work_dir, "known_hosts")
    with open(path, "w") as fh:
        fh.write(known_hosts_line(address, port, key))
    os.chmod(path, 0o600)
    return path
