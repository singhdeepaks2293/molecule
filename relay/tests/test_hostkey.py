"""Host-key verification tests (Relay Design §3.5 / §2.6).

Fingerprint formats + known-hosts line building use small fake key
objects (no paramiko needed). The live Transport pre-check needs
paramiko + a real SSH server and is covered by the live tests.
"""

import base64
import hashlib

from molecule_relay.hostkey import (
    HostKeyMismatch,
    fingerprint_matches,
    known_hosts_line,
    md5_fingerprint_hex,
    sha256_fingerprint_b64,
    verify_presented_key,
)


class FakeKey:
    """Minimal stand-in for a paramiko PKey (get_name/get_fingerprint/asbytes/get_base64)."""

    def __init__(self, name="ssh-ed25519", blob=b"fake-key-blob-0123456789"):
        self._name = name
        self._blob = blob

    def get_name(self):
        return self._name

    def get_fingerprint(self):
        return hashlib.md5(self._blob).digest()

    def asbytes(self):
        return self._blob

    def get_base64(self):
        return base64.b64encode(self._blob).decode("ascii")


def test_md5_fingerprint_format():
    key = FakeKey()
    fp = md5_fingerprint_hex(key)
    parts = fp.split(":")
    assert len(parts) == 16
    assert all(len(p) == 2 for p in parts)
    assert fp == ":".join("%02x" % b for b in hashlib.md5(b"fake-key-blob-0123456789").digest())


def test_sha256_fingerprint_matches_openssh_form():
    key = FakeKey()
    fp = sha256_fingerprint_b64(key)
    expected = base64.b64encode(hashlib.sha256(b"fake-key-blob-0123456789").digest()).decode().rstrip("=")
    assert fp == expected


def test_fingerprint_matches_both_formats():
    key = FakeKey()
    assert fingerprint_matches(md5_fingerprint_hex(key), key)
    assert fingerprint_matches("SHA256:" + sha256_fingerprint_b64(key), key)
    assert not fingerprint_matches("SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", key)
    assert not fingerprint_matches("00:11:22:33:44:55:66:77:88:99:aa:bb:cc:dd:ee:ff", key)


def test_sha256_fingerprint_matches_ssh_keygen_vector():
    # Real ECDSA key; ssh-keygen -lf prints:
    # 256 SHA256:R2ytczy9SjFZSMxMNNaj12YKsZGrhaRh2nZgy3PiVTg (ECDSA)
    blob = base64.b64decode(
        "AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBK+cVIIfaBYS+5ekJLvPBm1fd1IaRpXUxkRweL5j9yFTmN+C66BTuuvkomI16U34CJ3FDV1axV0lRL0KsrV8k00="
    )
    key = FakeKey(name="ecdsa-sha2-nistp256", blob=blob)
    assert sha256_fingerprint_b64(key) == "R2ytczy9SjFZSMxMNNaj12YKsZGrhaRh2nZgy3PiVTg"
    assert fingerprint_matches("SHA256:R2ytczy9SjFZSMxMNNaj12YKsZGrhaRh2nZgy3PiVTg", key)
    assert fingerprint_matches("SHA256:R2ytczy9SjFZSMxMNNaj12YKsZGrhaRh2nZgy3PiVTg=", key)
    assert fingerprint_matches("MD5:" + md5_fingerprint_hex(key), key)


def test_verify_presented_key_accepts_match():
    key = FakeKey()
    verify_presented_key(
        {"algorithm": "ssh-ed25519", "fingerprint": "SHA256:" + sha256_fingerprint_b64(key)},
        key,
    )


def test_verify_presented_key_rejects_wrong_fingerprint():
    key = FakeKey()
    try:
        verify_presented_key(
            {"algorithm": "ssh-ed25519", "fingerprint": "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"},
            key,
        )
    except HostKeyMismatch:
        pass
    else:
        raise AssertionError("expected HostKeyMismatch")


def test_verify_presented_key_rejects_wrong_algorithm():
    key = FakeKey()
    try:
        verify_presented_key(
            {"algorithm": "ssh-rsa", "fingerprint": "SHA256:" + sha256_fingerprint_b64(key)},
            key,
        )
    except HostKeyMismatch:
        pass
    else:
        raise AssertionError("expected HostKeyMismatch")


def test_known_hosts_line_standard_and_nonstandard_port():
    key = FakeKey()
    line = known_hosts_line("10.0.0.10", 22, key)
    assert line.startswith("10.0.0.10 ssh-ed25519 ")
    line2 = known_hosts_line("10.0.0.10", 2222, key)
    assert line2.startswith("[10.0.0.10]:2222 ssh-ed25519 ")


def test_verify_presented_key_any_trusted_match():
    key = FakeKey(name="ecdsa-sha2-nistp256")
    verify_presented_key(
        {"algorithm": "ssh-ed25519", "fingerprint": "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
         "trusted": [
             {"algorithm": "ssh-ed25519", "fingerprint": "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"},
             {"algorithm": "ecdsa-sha2-nistp256", "fingerprint": "SHA256:" + sha256_fingerprint_b64(key)},
         ]},
        key,
    )
    try:
        verify_presented_key(
            {"algorithm": "ssh-ed25519", "fingerprint": "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
             "trusted": [{"algorithm": "ssh-ed25519", "fingerprint": "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}]},
            key,
        )
    except HostKeyMismatch:
        pass
    else:
        raise AssertionError("expected HostKeyMismatch when no trusted entry matches")
