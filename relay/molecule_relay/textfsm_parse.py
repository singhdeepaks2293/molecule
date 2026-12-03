"""TextFSM parsing in the Relay worker (Step 17 Checks Design §7).

The Rust engine never parses CLI text; the worker collects raw output,
applies the engine-resolved template, and returns parsed rows plus the
raw-output hash. The engine evaluates assertions over rows.

Rules enforced here (Design §7.4–§7.5):
- The template body's SHA-256 is verified against the envelope hash
  BEFORE parsing; a mismatch refuses the job fail-closed
  (``TEMPLATE_HASH_MISMATCH``, failure kind ``protocol-response``).
- Compiled templates are cached by (template_id, template_version,
  template_sha256) — NEVER by name alone, so a re-published template
  under the same name cannot be confused with the old one.
- If the ``textfsm`` runtime is not importable, parsing reports
  ``parser-runtime-not-installed`` (an honest per-check status) instead
  of crashing — see ``ParserRuntimeNotInstalled``.
- A template captures only what its Values name. The built-in
  ``passwords`` template (Design Appendix A) captures username + type
  digit only; the secret VALUE is matched (``\\S+``) but never stored
  as a Value, so it can never leak into facts, evidence, or events.

``ntc_templates`` is NOT used here: this module parses with the
engine-resolved template body only. The curated ntc-templates subset
is the capability-facts path (``capabilities._try_ntc_parse``).
"""

from __future__ import annotations

import hashlib
import io
from typing import Any, Optional

# Failure code for a template whose body does not match the envelope
# hash (Design §7.5). The job is refused fail-closed with failure
# kind ``protocol-response``.
TEMPLATE_HASH_MISMATCH = "TEMPLATE_HASH_MISMATCH"

# Honest code for a worker whose ``textfsm`` runtime is missing
# (Design §7.7, shaped like ``relay-runtime-not-installed``).
PARSER_RUNTIME_NOT_INSTALLED = "parser-runtime-not-installed"

# Built-in ``passwords`` template (Checks Design Appendix A, verbatim).
# The secret value is matched but never captured: parsed records
# contain only username and type, so the hash can never leak into
# facts, events, or logs. Type 5 is banned by the pack (OPEN-C-7
# undecided at design time); the template itself is type-agnostic.
BUILTIN_PASSWORDS_TEMPLATE = """Value USERNAME (\\S+)
Value TYPE ([0-9])

Start
  ^username ${USERNAME} (privilege \\d+ )?(secret|password) ${TYPE} \\S+ -> Record
  ^enable secret ${TYPE} \\S+ -> Record
  ^\\s+password ${TYPE} \\S+ -> Record
"""

# Built-in FortiOS templates (issue #17, v0). Molecule-written for
# FortiOS 7.4 output, verified against the real Drones DRN-FGT
# v7.4.1,build2463 output (relay/tests/fixtures/
# drones_fortios_get_system_status.txt and
# drones_fortios_get_system_interface.txt, captured live 2026-12-04);
# not ntc-templates. Coverage is FortiOS 7.4.x only as rendered by
# DRN-FGT; 7.0/7.2/7.6 are untested. No secret is ever captured:
# the values are identity/state fields only (same rule as the
# passwords template). The get_system_status template records its
# single row at end-of-input (no explicit Record action — the same
# shape as the ntc-templates show-version template): every rule is
# Continue, and TextFSM returns the pending row when the input is
# exhausted. HA_MODE is the mode token only (the raw field carries a
# ", <role>" suffix on clustered units — "a-a, master"); HA_ROLE is
# captured separately. In get_system_interface, `speed` is optional
# (virtual interfaces may not render it) and `allowaccess` may be
# absent (port3 has none); a name-line with neither allowaccess nor
# role still records (last rule) with those fields empty.
BUILTIN_FORTIOS_GET_SYSTEM_STATUS_TEMPLATE = """Value MODEL (\\S+)
Value VERSION (.+)
Value SERIAL (\\S+)
Value HOSTNAME (\\S+)
Value OPERATION_MODE (\\S+)
Value VIRTUAL_DOMAIN (\\S+)
Value HA_MODE ([a-z-]+)
Value HA_ROLE (\\w+)
Value RELEASE_VERSION (\\S+)
Value BIOS_VERSION (\\S+)
Value FIPS_CC_MODE (\\S+)

Start
  ^Version:\\s+${MODEL}\\s+${VERSION} -> Continue
  ^Serial-Number:\\s+${SERIAL} -> Continue
  ^BIOS version:\\s+${BIOS_VERSION} -> Continue
  ^Hostname:\\s+${HOSTNAME} -> Continue
  ^Operation Mode:\\s+${OPERATION_MODE} -> Continue
  ^Current virtual domain:\\s+${VIRTUAL_DOMAIN} -> Continue
  ^Current HA mode:\\s+${HA_MODE},\\s+${HA_ROLE} -> Continue
  ^Current HA mode:\\s+${HA_MODE} -> Continue
  ^Release Version Information:\\s+${RELEASE_VERSION} -> Continue
  ^FIPS-CC mode:\\s+${FIPS_CC_MODE} -> Continue
"""

BUILTIN_FORTIOS_GET_SYSTEM_INTERFACE_TEMPLATE = """Value NAME (\\S+)
Value MODE (\\S+)
Value IP_ADDRESS (\\S+)
Value NETMASK (\\S+)
Value STATUS (\\S+)
Value TYPE (\\S+)
Value MTU (\\d+)
Value SPEED (\\S+)
Value ALLOWACCESS (.+?)
Value ROLE (\\S+)

Start
  ^name:\\s+${NAME}\\s+mode:\\s+${MODE}\\s+ip:\\s+${IP_ADDRESS}\\s+${NETMASK}\\s+status:\\s+${STATUS}\\s+type:\\s+${TYPE}\\s+mtu:\\s+${MTU}(?:\\s+speed:\\s+${SPEED})? -> Continue
  ^name:.*allowaccess:\\s+${ALLOWACCESS}\\s+role:\\s+${ROLE} -> Record
  ^name:.*role:\\s+${ROLE} -> Record
  ^name: -> Record
"""

# Compiled-template cache: (template_id, template_version,
# template_sha256) -> compiled TextFSM object. Keyed by the triple,
# never by name alone.
_compiled_cache: dict[tuple[str, str, str], Any] = {}


class TemplateHashMismatch(Exception):
    """The template body does not match its envelope SHA-256."""

    def __init__(self, template_id: str) -> None:
        super().__init__("template hash mismatch: %s" % template_id)
        self.template_id = template_id
        self.code = TEMPLATE_HASH_MISMATCH


class ParserRuntimeNotInstalled(Exception):
    """The ``textfsm`` library is not importable in this worker."""

    def __init__(self) -> None:
        super().__init__("textfsm is not installed in the worker")
        self.code = PARSER_RUNTIME_NOT_INSTALLED


def sha256_hex(body: str) -> str:
    """SHA-256 of a template body (or raw output), hex-encoded."""
    return hashlib.sha256(body.encode("utf-8")).hexdigest()


def verify_template_hash(body: str, sha256: Optional[str], template_id: str = "<unknown>") -> bool:
    """Verify a template body against its envelope hash BEFORE parsing.

    Returns True on match. Raises :class:`TemplateHashMismatch` on a
    mismatch — including a missing (``None``) expected hash, which can
    never verify. The caller refuses the job fail-closed.
    """
    if not isinstance(sha256, str) or not sha256:
        raise TemplateHashMismatch(template_id)
    if sha256_hex(body) != sha256:
        raise TemplateHashMismatch(template_id)
    return True


def _load_textfsm() -> Any:
    """Import the ``textfsm`` module lazily.

    Lazy so the missing-runtime path is testable (and so importing this
    module never fails on a worker without the parser installed).
    Raises :class:`ParserRuntimeNotInstalled` when unavailable.
    """
    try:
        import textfsm
    except ImportError as exc:
        raise ParserRuntimeNotInstalled() from exc
    return textfsm


def _compile_template(textfsm: Any, body: str) -> Any:
    """Compile a template body from an in-memory string."""
    return textfsm.TextFSM(io.StringIO(body))


def get_compiled_template(
    template_id: str,
    template_version: str,
    template_sha256: str,
    body: str,
) -> Any:
    """Return the compiled template for the (id, version, hash) triple.

    The hash MUST already have been verified with
    :func:`verify_template_hash` before this is called; the cache key
    is the triple, never the template name alone.
    """
    key = (template_id, template_version, template_sha256)
    compiled = _compiled_cache.get(key)
    if compiled is None:
        textfsm = _load_textfsm()
        compiled = _compile_template(textfsm, body)
        _compiled_cache[key] = compiled
    return compiled


def parse_with_template(
    body: str,
    output: str,
    template_id: Optional[str] = None,
    template_version: Optional[str] = None,
    template_sha256: Optional[str] = None,
) -> dict[str, Any]:
    """Parse ``output`` with the given template body.

    Returns ``{"headers": [...], "rows": [{col: str, ...}, ...]}`` —
    rows as a list of dicts, values always strings (an unmatched Value
    yields ``""``). When the (id, version, hash) triple is supplied,
    the compiled template is cached under it (after the caller has
    verified the hash); without the triple the template is compiled
    fresh and not cached.

    Raises :class:`ParserRuntimeNotInstalled` when ``textfsm`` is not
    importable, and the ``textfsm`` error (e.g.
    ``TextFSMTemplateError``) when the template cannot compile or
    cannot parse the output. The caller maps those to the per-check
    ``parse_failed`` status.
    """
    textfsm = _load_textfsm()
    if template_id is not None and template_version is not None and template_sha256 is not None:
        compiled = get_compiled_template(template_id, template_version, template_sha256, body)
    else:
        compiled = _compile_template(textfsm, body)
    # A cached TextFSM object accumulates records across ParseText
    # calls (ParseText returns self._result without clearing it), so
    # a reused template would return every earlier job's rows again
    # alongside the new ones. Reset() is the public API for this:
    # it preserves the compiled FSM and clears the result table and
    # the current record. Harmless on a freshly compiled FSM.
    # (Found by the bare-name regression test, 2026-12-03: the second
    # parse of the same template returned 6 rows instead of 3.)
    compiled.Reset()
    parsed_rows = compiled.ParseText(output)
    headers = list(compiled.header)
    rows = [
        {headers[i]: ("" if value is None else str(value)) for i, value in enumerate(row)}
        for row in parsed_rows
    ]
    return {"headers": headers, "rows": rows}


def clear_template_cache() -> None:
    """Drop all cached compiled templates (tests only)."""
    _compiled_cache.clear()
