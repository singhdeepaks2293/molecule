"""Redaction tests (Relay Design §8).

Patterns + exact credential match; the single scrubbing logging
handler; evidence scanning. No netmiko needed.
"""

import io
import logging

from molecule_relay.redaction import (
    REGISTRY,
    RedactingHandler,
    scrub_text,
    scan_bytes,
    setup_logging,
)


def test_password_assignment_scrubbed():
    scrubbed, hits = scrub_text("interface up\npassword hunter2\nok")
    assert "hunter2" not in scrubbed
    assert "[REDACTED]" in scrubbed
    assert "password-assignment" in hits


def test_secret_and_token_assignments_scrubbed():
    scrubbed, hits = scrub_text("api_key: abc123\ntoken=tok-xyz\nsecret: s3cr3t")
    assert "abc123" not in scrubbed and "tok-xyz" not in scrubbed and "s3cr3t" not in scrubbed
    assert "secret-assignment" in hits


def test_pem_block_scrubbed_whole():
    text = "key:\n-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEA\n-----END RSA PRIVATE KEY-----\nafter"
    scrubbed, hits = scrub_text(text)
    assert "MIIEowIBAAKCAQEA" not in scrubbed
    assert "pem-private-key" in hits
    assert scrubbed.endswith("after")


def test_snmp_community_and_enable_secret_scrubbed():
    scrubbed, hits = scrub_text("snmp-server community public RO\nenable secret myenable\nok")
    assert "public" not in scrubbed and "myenable" not in scrubbed
    assert "snmp-community" in hits
    assert "enable-secret" in hits


def test_username_password_assignment_scrubbed():
    scrubbed, hits = scrub_text("username admin password hunter2 privilege 15")
    assert "hunter2" not in scrubbed
    assert "username-password" in hits


def test_exact_credential_match_scrubbed_even_without_pattern():
    # A credential echoed bare (no "password =" around it) is still caught.
    scrubbed, hits = scrub_text("banner motd ^C hello CANARY-VALUE-123 world ^C", secrets=["CANARY-VALUE-123"])
    assert "CANARY-VALUE-123" not in scrubbed
    assert "exact-credential-match" in hits


def test_clean_text_untouched():
    text = "GigabitEthernet0/0 is up, line protocol is up\n  2 interfaces up, 1 down"
    scrubbed, hits = scrub_text(text)
    assert scrubbed == text
    assert hits == []


def test_scan_bytes_redacts_text_artifacts():
    data = b"hostname sw\npassword hunter2\n"
    scanned, hits = scan_bytes(data, secrets=[])
    assert b"hunter2" not in scanned
    assert b"[REDACTED]" in scanned
    assert "password-assignment" in hits


def test_scan_bytes_passes_binary_through():
    data = bytes(range(256))
    scanned, hits = scan_bytes(data, secrets=[])
    assert scanned == data
    assert hits == []


def test_scrub_value_walks_structure_without_breaking_json():
    import json

    from molecule_relay.redaction import scrub_value

    value = {
        "redactionLog": [{"artifact": "ev_01", "pattern": "username-password"}],
        "summary": "password=hunter2 leaked?",
        "nested": ["clean", {"k": "token abc"}],
    }
    scrubbed, hits = scrub_value(value)
    # Valid JSON after scrubbing, and the pattern-name string itself
    # survived (a serialized-JSON scan used to eat its closing quote).
    assert json.loads(json.dumps(scrubbed)) == scrubbed
    assert scrubbed["redactionLog"][0]["pattern"] == "username-password"
    assert "hunter2" not in scrubbed["summary"]
    assert "abc" not in scrubbed["nested"][1]["k"]
    assert "password-assignment" in hits


def test_logging_handler_scrubs_records():
    stream = io.StringIO()
    logger = setup_logging(stream)
    REGISTRY.set_secrets(["TOPSECRET-VALUE"])
    try:
        logger.info("job started password=hunter2 and TOPSECRET-VALUE here")
    finally:
        REGISTRY.clear()
    out = stream.getvalue()
    assert "hunter2" not in out
    assert "TOPSECRET-VALUE" not in out
    assert "[REDACTED]" in out


def test_library_loggers_are_critical():
    stream = io.StringIO()
    setup_logging(stream)
    for name in ("nornir", "netmiko", "paramiko", "ntc_templates", "textfsm"):
        assert logging.getLogger(name).level == logging.CRITICAL


# ---------------------------------------------------------------- Step 17: bare identifiers
def test_bare_identifiers_survive_scrubbing():
    # Step 17 regression: the assignment patterns used to allow ZERO
    # separator between the keyword and the "value", so they ate bare
    # identifiers — the Appendix A check name
    # "all-secrets-type-6-or-9", the template id "passwords", and the
    # config keyword "password-encryption" all came back [REDACTED]
    # in worker results, breaking engine correlation. A keyword with
    # no separated value is not a secret assignment.
    for text in (
        "passwords",
        "all-secrets-type-6-or-9",
        "service password-encryption",
        "templateId: passwords",
        "secret-key",
    ):
        scrubbed, hits = scrub_text(text)
        assert scrubbed == text, text
        assert not hits, (text, hits)


def test_separated_assignments_still_scrubbed():
    # The tightening above must not let a real assignment through.
    for text in (
        "password hunter2",
        "password 7 abc123",
        "password=<redacted>",
        "secret 9 $9$hashvalue",
        "token: abc123",
        "api_key: abc123",
    ):
        scrubbed, hits = scrub_text(text)
        assert "[REDACTED]" in scrubbed, text
        assert hits, text


def test_eos_secret_sha512_hash_scrubbed_issue18():
    # EOS: type token between keyword and hash must not leave hash.
    for text in (
        "username admin privilege 15 role network-admin secret sha512 sha256$admin$8b1b049e",
        "secret sha512 $6$rounds=5000$hashvalue",
        "enable secret sha256 abc123hash",
        "password enc ENCvalue123",
    ):
        scrubbed, hits = scrub_text(text)
        assert "8b1b049e" not in scrubbed and "hashvalue" not in scrubbed, text
        assert "abc123hash" not in scrubbed and "ENCvalue123" not in scrubbed, text
        assert "[REDACTED]" in scrubbed and hits, text
