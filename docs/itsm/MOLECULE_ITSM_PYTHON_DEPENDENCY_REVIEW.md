# Molecule ITSM — Python Dependency Review (Step 15)

**Status: REVIEW ONLY — NOT APPROVED, NOT INSTALLED. 2026-12-02.**
Nothing in this document approves, installs, downloads, or pins
any package. Every package below needs a separate per-package
user approval (P3/P4) before Step 16 may use it, under the
project rule "no dependency without user approval" (one approval
per dependency — the Dependency & Licence Audit doc §6 rule 1).
This document is the review that P3/P4 will be decided from.

**How the versions below were checked.** Each version, licence
and maintenance claim was checked on 2026-12-02 against PyPI
(via search results citing PyPI release pages) and, where noted,
against the package's own changelog or a dated third-party
check. The v4 plan's numbers were NOT trusted — every figure
below is a fresh check, and where a check could not confirm a
claim it is marked **NOT VERIFIED** rather than asserted. A
"checked 2026-12-02" version will move: Step 16 must re-verify
the latest version, the licence, and the security advisories
for the exact pinned version at implementation time (the same
rule as the Kafka evaluation's OPEN-13 conditions).

**Scope.** The packages in §2 are the Relay's shortlist only:
the libraries the Python worker needs to collect facts, fetch
and apply configs, render templates, and speak NETCONF. The
list is deliberately small. Ansible, pyATS/Genie, and NetBox
are NOT in scope for the Relay (they are large, opinionated
platforms, not libraries the worker embeds) and are not
reviewed here.

## 1. What the worker needs (and therefore what is reviewed)

| Need | Package(s) that fill it |
|---|---|
| Task runner + per-job inventory + threaded execution | `nornir` |
| CLI over SSH, per-vendor drivers | `netmiko` (via `nornir-netmiko`) |
| Vendor-neutral getters + candidate config (load/compare/commit/discard/rollback) | `napalm` (via `nornir-napalm`) |
| Config templating (sandboxed) | `Jinja2` |
| SSH transport underneath Netmiko | `paramiko` (transitive, but reviewed on its own because it is the SSH layer and the logging risk) |
| NETCONF client | `ncclient` (transitive via NAPALM, and direct for NETCONF capabilities) |
| Fast SSH/CLI alternative (later, not first) | `scrapli` / `nornir-scrapli` |
| Result printing / small helpers | `nornir-utils` |

## 2. Per-package review

### 2.1 `nornir` — the task runner

| | |
|---|---|
| Checked version | **3.6.1** (released 30 Oct 2026, PyPI). A 3.7 pre-release line exists (3.7.0b1 documented; 3.7.0a1 also listed) — pre-releases are NOT candidates for pinning. |
| Licence | **Apache-2.0** (PyPI + the 2026-10-22 comparison table). Compatible with the project's MIT/Apache family. |
| Maintenance | Active, with a steward change: OpsMill became Nornir's steward in June 2026; 3.6.0 released 2 Aug 2026, 3.6.1 on 30 Oct 2026. Nornir 3.x ships no plugins — plugins are separate packages (§2.3, §2.5, §2.8). Python 3.10+. |
| What it is for in Molecule | The worker's task runner and per-job inventory holder (Relay Design §4.3, §5): it builds the in-memory inventory from the validated envelope, runs one task function per capability across the envelope's target list with a Core-set thread count, and aggregates per-target results. It does NOT talk to devices itself. |
| Transitive deps of note | Small core (PyYAML, etc. — the exact set is resolved at pin time; re-check with `pip freeze` in Step 16). No network-service or compiled-C dependency in the core. |
| Known risks | (a) The 3.7 line adds typed results/Operations — a new API surface; pinning 3.6.1 avoids it, but 3.7's release will make 3.6.x the old line. (b) Nornir's value is the runner; its plugin ecosystem's maintenance varies per plugin (see §2.3's staleness warning). (c) Default runner is 20 threads — Core sets the limits, never Nornir's defaults (Relay Design §10). |
| Proposed pin (for approval) | `nornir==3.6.1` — exact pin, not a range. Re-verify at implementation. |

### 2.2 `netmiko` — CLI over SSH

| | |
|---|---|
| Checked version | **4.8.0** (released 21 Sep 2026, PyPI). |
| Licence | **MIT** (PyPI + GitHub). Compatible. |
| Maintenance | Actively maintained by Kirk Byers (Twin Bridges) + community. 4.8.0 documents 8 regularly-tested, 61 limited-testing, 68 experimental platforms (PLATFORMS.md at v4.8.0). Python 3.10–3.14. |
| What it is for in Molecule | The primary device driver for CLI platforms (IOS, IOS-XE, NX-OS, EOS, Junos over SSH): `send_command` for reads, `send_config_set` for applies. It is what `config.fetch`, `config.apply`, `precheck.run` and `verify.run` call, through the `nornir-netmiko` task wrapper. |
| Transitive deps of note | `paramiko` (§2.6), `scp`, `pyserial`, `textfsm`, `ntc-templates` (parsers — see §3). Netmiko 4.x deprecates `delay_factor` in favour of `read_timeout` (removal slated for Netmiko 5) — Step 16 must use `read_timeout`, not the deprecated knob. Optional extras: `bulk-encrypt`, `par4` (Paramiko 4 compatibility). |
| Known risks | (a) **Verbose logging:** Netmiko logs session content at debug level, including credentials if debug logging is enabled — the Relay Design §8 mitigation (loggers to `CRITICAL` + a scrubbing handler) is mandatory, not optional, for this package. (b) Platform coverage is tiered: only 8 platforms are "regularly tested" — the first platform (A1) must be one of them, and a platform in the experimental tier is not a first-platform candidate. (c) Netmiko 5 (with the `delay_factor` removal) will arrive; the pin must be revisited then. |
| Proposed pin | `netmiko==4.8.0`. |

### 2.3 `nornir-netmiko` — the Nornir plugin for Netmiko

| | |
|---|---|
| Checked version | **1.1.0** (released 29 Nov 2026, PyPI). Supersedes 1.0.1 (7 Dec 2023). Pin amended by user decision 2026-12-02 (see below). |
| Licence | **Apache-2.0** (verified 2026-12-02 via PyPI metadata for the released 1.1.0 artifact — licence unchanged from 1.0.1, whose "NOT VERIFIED" flag was resolved the same way. The staleness flag below is resolved by the 1.1.0 release.) |
| Maintenance | **STALENESS FLAG RESOLVED by the 1.1.0 release (29 Nov 2026).** The ~3-year gap (Dec 2023 → Nov 2026) ended with a fresh release three days before this review pass. 1.1.0 requires `netmiko>=4.8.0` + `nornir>=3.5.0` and Python ≥ 3.11 (PyPI metadata, verified 2026-12-02) — the same bounds as 1.0.1, so the pin change is not a range change. The remaining maintenance note is the same as for any thin glue: its job is small (a connection plugin + task wrappers around Netmiko's API), and if Netmiko 5 changes the API surface this plugin wraps, a fix depends on an upstream release. The fallback (own glue, ~100 lines, calling Netmiko directly from a Nornir task function) stays cheap and available. |
| What it is for in Molecule | The glue between Nornir's inventory/runner and Netmiko's connection: `netmiko_send_command` / `netmiko_send_config` tasks. Without it, Step 16 would write its own (small) glue — which is the fallback if this plugin is rejected. |
| Known risks | The plugin is the thinnest layer in the stack, so the fallback (own glue, ~100 lines, calling Netmiko directly from a Nornir task function) is cheap and should be kept in mind as the alternative if approval is withheld. |
| Approved pin | `nornir-netmiko==1.1.0` — APPROVED by user decision 2026-12-02, amending the conditionally approved `1.0.1` pin. 1.1.0's API surface relied on by the design (connection plugin passing inventory `extras` to `ConnectHandler`; `netmiko_send_command(task, command_string, use_timing=False, enable=False, **kwargs)` returning `Result(result=output)`) was verified against the 1.1.0 sdist in Step 16 — see §4 / the Step 16 pin record. |

### 2.4 `napalm` + `nornir-napalm` — vendor-neutral getters + candidate config

| | |
|---|---|
| Checked version | `napalm` **5.2.0** (released 27 Jul 2026, PyPI; 5.1.0 Mar 2026, 5.1.1 Jul 2026). `nornir-napalm` **0.6.0** (released 3 Aug 2026, PyPI). |
| Licence | `napalm`: **Apache-2.0** (PyPI + FreshPorts + health index 83/100, "Excellent"). `nornir-napalm`: **NOT VERIFIED in this pass** (by David Barroso; re-check at approval — do not assume it shares NAPALM's licence). |
| Maintenance | `napalm` is actively released (5.0.0 Apr 2024 → 5.2.0 Jul 2026; org-backed, shared stewardship). One health signal is mixed: an automated health report (Nov 2026) scored its "Maintained" sub-metric 0/7.5 on 90-day commit/issue activity even while the release recency scored well — treat that as "releases happen, day-to-day activity is bursty", not as abandonment, and re-check at implementation. `nornir-napalm` 0.6.0 is current (Aug 2026). Python 3.9+ for NAPALM ≥ 5.1.0. |
| What it is for in Molecule | The vendor-neutral layer: the same `get_facts()` / `get_interfaces()` / `get_config()` getters on every supported vendor, and the candidate-config workflow (`load_merge_candidate` / `load_replace_candidate`, `compare_config`, `commit_config` / `discard_config`, `rollback`) that maps directly onto Molecule's dry-run → apply → rollback pipeline (Relay Design §11). Core drivers shipped with 5.2.0: `eos`, `ios`, `iosxr`, `iosxr_netconf`, `junos`, `nxos`, `nxos_ssh`; other platforms are community drivers (not in scope for Step 16). |
| Transitive deps of note | **Large.** Installing NAPALM 5.2.0 pulls ~42 packages, including `netmiko`, `paramiko`, `ncclient`, `jinja2`, `junos-eznc`, `lxml`, `netaddr`, `netutils`, `pyeapi`, `pyyaml`, `requests`, `textfsm`, `ttp`, `ttp-templates`, `typing-extensions`. This is the biggest transitive footprint in the shortlist, and every one of those packages inherits the pin-and-review rule: Step 16 must record the resolved `pip freeze` and review any licence that is not MIT/Apache/BSD. `requests` in particular brings an HTTP client into the worker — the worker must not use it to fetch arbitrary URLs (the Relay has no URL-fetching capability; see the Threat Model's SSRF note). |
| Known risks | (a) Footprint (above) — NAPALM is the heaviest dependency proposed, and its value (vendor-neutral getters + candidate config) must be weighed against Netmiko-only operation for the first platform. If the first platform's driver is Netmiko-only, NAPALM can be deferred to the second platform. (b) The IOS/NX-OS drivers sit on top of Netmiko, so a Netmiko bug is a NAPALM bug on those platforms. (c) Community drivers are out of scope — a platform whose only NAPALM driver is a community driver is not a NAPALM platform for Molecule until that driver is reviewed on its own. |
| Proposed pin | `napalm==5.2.0`, `nornir-napalm==0.6.0`. |

### 2.5 `Jinja2` — templating (sandboxed)

| | |
|---|---|
| Checked version | **3.1.6** (PyPI / FreshPorts / MSYS2 — the current stable; 3.1.6 is the version every Oct–Nov 2026 check pins). |
| Licence | **BSD-3-Clause** (PyPI metadata + Pallets). Compatible. |
| Maintenance | Stable and actively maintained by Pallets; 3.1.x is the long-lived stable line. No maintenance concern. |
| What it is for in Molecule | `plan.render` (A2, Relay Design §12): rendering stored templates with validated inputs into candidate configs, under `jinja2.sandbox.SandboxedEnvironment`. Jinja2 is also a transitive dependency of NAPALM, so it arrives with the stack either way — the review is about its direct use as the renderer, not about its presence. |
| Transitive deps of note | `MarkupSafe` (≥ 2.0). Small. |
| Known risks | (a) The sandbox is not magic: `SandboxedEnvironment` blocks the known escape routes, but a template that is itself malicious (or a filter that is allow-listed wrongly) can still produce a dangerous *output* — which is why the whitelist schema (§12.2 of the Relay Design doc) is the backstop, not the sandbox alone. (b) Jinja2's history includes sandbox escapes in older versions (CVE-2024/2025 era, fixed in 3.1.x) — the exact pin matters, and Step 16 must check the pinned version against the advisory database at implementation time. |
| Proposed pin | `Jinja2==3.1.6`. |

### 2.6 `paramiko` — the SSH layer

| | |
|---|---|
| Checked version | **5.1.0** (released 17 Oct 2026, per the Paramiko changelog: 5.1.0 and 5.0.1 both 17 Oct 2026; 5.0.0 on 9 May 2026). |
| Licence | **LGPL-2.1** (PyPI + repo licence file). **This is the only copyleft-family licence in the shortlist.** LGPL-2.1 permits use as a library in a larger work without imposing copyleft on the work, provided the library is dynamically linked / replaceable and the LGPL terms (licence text, source availability for the library, no further restrictions) are honoured. It is compatible with Molecule's use (imported as a Python library, replaceable by upgrading the venv) — but it is a different licence class from everything else here, and the licence sign-off at approval time must explicitly record the LGPL-2.1 position (as the Dependency & Licence Audit doc did for Elasticsearch's ELv2: name the licence, state the use, record the obligations). Do not approve this package without that record. |
| Maintenance | Actively maintained; audited by Quarkslab (engagement Nov 2025, reported 2026) with a recommendation to move to 5.0. Python 3.9+. ~103M downloads/month (inspect.software, Oct 2026) — the most widely used package in this review by far. |
| What it is for in Molecule | The SSHv2 transport underneath Netmiko (and NAPALM's IOS/NX-OS drivers, and `ncclient`'s SSH transport). The worker does not call Paramiko directly in Step 16's design — it arrives transitively — but it is reviewed on its own because it IS the SSH layer: its logging, its host-key policy, and its vulnerabilities are the Relay's SSH risks. |
| Transitive deps of note | `bcrypt`, `cryptography`, `pynacl`, `invoke` (all per the 5.0.0 dependency closure). `cryptography` is a compiled (Rust) package — the one native-code dependency in the Python stack, and the reason the venv's platform wheel matters (see the Packaging doc). |
| Known risks | (a) **CVE-2026-44405** (LOW, published 6 May 2026): SHA-1 use compromising data integrity in < 5.0.0, fixed in 5.0.0. Pinning ≥ 5.0.0 is mandatory; anything older is refused. (b) **Logging:** Paramiko logs authentication details at debug level — same mitigation as Netmiko (§8 of the Relay Design doc). (c) **Host-key policy:** Paramiko's default `AutoAddPolicy` (accept any host key) is NEVER acceptable for Molecule. The worker must use `RejectPolicy` + a known-hosts check against the stored endpoint record (or `WarningPolicy` + a recorded mismatch that fails the job — the exact policy is a Step 16 detail, but "accept anything" is refused here, in advance). A host-key mismatch maps to `connectivity` with code `HOST_KEY_MISMATCH` (Relay Design §9). (d) LGPL-2.1 (above). |
| Proposed pin | `paramiko==5.1.0` (minimum 5.0.0 — the CVE floor). |

#### LGPL-2.1 obligations checklist (Step 15 review, 2026-12-02 — mapped to the Docker build)

LGPL-2.1 permits use as a library in a larger work without
imposing copyleft on the work, provided the library is
dynamically linked / replaceable and the LGPL terms are
honoured. Step 16 must satisfy each item below and record
the evidence in the lockfile review; an item left undone is
a release blocker for the Relay image.

| # | Obligation | How Step 16 satisfies it (Docker build) |
|---|---|---|
| L1 | Include the licence text | Paramiko's `LICENSE` text is copied into the image (e.g. `/app/licenses/paramiko-LICENSE`) by the Dockerfile build stage, and the file's presence is asserted by the Step 16 verify script. |
| L2 | Source availability for the library | The exact source distribution used is recorded in the lockfile review (PyPI sdist URL + SHA-256 hash for `paramiko==5.1.0`); the sdist reference is retained in the repo so the corresponding source can be produced on request. The image is built FROM the released sdist/wheel, not from a private fork. |
| L3 | Replaceability (no static linking) | Paramiko is imported as an ordinary Python library from the venv (`site-packages/paramiko`); it is not statically linked into any binary and not vendored into Molecule's code. It is replaceable by rebuilding the image with a new pin — no Molecule code change is needed to swap the Paramiko version, and no mechanism in the image prevents that rebuild. |
| L4 | No further restrictions | Molecule imposes no additional restrictions on Paramiko's use: the venv is not locked down, the library is not obfuscated, and the user may replace it by rebuilding the image. The Relay worker's use (SSH transport under Netmiko) is an ordinary library use. |
| L5 | Modified versions (if any) | Step 16 ships Paramiko unmodified. If a future step ever patches it, the patch + the modified source must be published under LGPL-2.1 alongside the image — recorded here now so the rule is not rediscovered later. |

### 2.7 `ncclient` — NETCONF

| | |
|---|---|
| Checked version | **0.7.1** upstream (first reported 16 Mar 2026; 0.7.0 released 12 Mar 2026, FreshPorts). |
| Licence | **Apache-2.0** (FreshPorts). Compatible. |
| Maintenance | Maintained (0.6.15 → 0.7.0 in Mar 2026, PEP 517 build switch). Small, single-purpose library. Python 3.10+ (per the NETCONF ecosystem's current floor — re-verify at pin time). |
| What it is for in Molecule | The NETCONF client for NETCONF-capable platforms (Junos, IOS-XE NETCONF): `get_config`, `edit-config`, `<rpc-error>` handling. Used directly by the worker for NETCONF capabilities, and transitively by NAPALM's `iosxr_netconf`/`junos` drivers. |
| Transitive deps of note | `paramiko`, `lxml` (XML parsing — a compiled C dependency; the venv's platform wheel matters, see the Packaging doc). |
| Known risks | (a) Small maintenance base — a single-purpose library with a small team; a NETCONF protocol edge case is more likely to be an upstream bug than a Molecule bug, and the fix path is slower. (b) XML parsing of device output is untrusted-input parsing (Threat Model T11): `lxml` must be used with entity expansion disabled (no XXE), and device-returned XML is never executed or interpolated. |
| Proposed pin | `ncclient==0.7.1`. |

### 2.8 `nornir-scrapli` + `scrapli` — the Scrapli 2.0 transition (NOT recommended for Step 16)

| | |
|---|---|
| Checked versions | `scrapli` (1.x line, CalVer): **2026.11.12** (Nov 12 2026, PyPI). `scrapli2` (the 2.0 line, new distribution name): **2.0.4** (Nov 12 2026, PyPI; 2.0.0 on 3 Oct 2026, after release candidates from May 2026). `nornir-scrapli`: **2026.10.13** (PyPI, ~Nov 2026) — newer than the 2025.1.30 release every Oct 2026 check cited; **2025.1.30** (31 Jan 2025) was the latest at the time of those checks. |
| Licence | `scrapli` / `scrapli2`: **NOT VERIFIED in this pass.** `nornir-scrapli`: **NOT VERIFIED in this pass.** (Do not assume MIT — re-check at any future approval.) |
| Maintenance | **In transition, and the transition is the risk.** The facts, as checked: (1) Scrapli 2.0 moved to a new distribution name (`scrapli2`) with a new versioning scheme (2.0.x), while the old `scrapli` name continues on CalVer (2026.11.12). Two live lines under two names is a real source of confusion — pinning the wrong one is easy. (2) `nornir-scrapli` 2025.1.30 imported cleanly with `scrapli` 2025.1.30 and **failed on import with `scrapli` 2026.10.3** (verified Oct 2026, rconfig) — the plugin and the library drift apart, and the combination must be pinned as a pair, not independently. (3) A Nov 2026 `nornir-scrapli` 2026.10.13 release exists (PyPI release list; also cited in the NORFAB changelog as an upgrade from 2025.1.30) — whether it pairs with `scrapli2` 2.0.x or with `scrapli` 1.x CalVer was **NOT VERIFIED in this pass** and must be checked before any pin. (4) Snyk's advisor (based on the 2025.1.30 release) rated `nornir-scrapli` "Inactive" (no commits in 6 months at that time) — stale data now that 2026.10.13 exists, but a signal that the plugin's maintenance is thin. |
| What it would be for in Molecule | A faster, more structured SSH/CLI alternative to Netmiko for later platforms — NOT for Step 16. Scrapli's value (speed, structured output, NETCONF driver) is real, but the 2.0 transition means the ground is moving under it right now. |
| Recommendation | **DEFER.** Do not pin `scrapli` / `scrapli2` / `nornir-scrapli` for Step 16. Re-evaluate after the 2.0 line stabilises and the `nornir-scrapli` pairing is verified (which `scrapli2` version it imports against, on which Python). The Netmiko path covers the first platform; Scrapli is an optimisation, not a blocker. |
| Proposed pin | None. |

### 2.9 `nornir-utils` — helpers

| | |
|---|---|
| Checked version | **0.3.0** (released 3 Aug 2026, PyPI). |
| Licence | **NOT VERIFIED in this pass.** (By David Barroso; re-check at approval.) |
| Maintenance | Current (Aug 2026, alongside `nornir-napalm` 0.6.0 and `nornir-jinja2` 1.0.0 — the same author's same-day releases, which suggests a coordinated Nornir-ecosystem release). |
| What it is for in Molecule | Small helpers: `print_result` (NOT used — the worker never prints results to a terminal), `YAMLInventory` (NOT used — inventory is in-memory per job, Relay Design §5), `load_credentials` (NOT used — credentials come from Core's secret store, never a file), `write_file` (possibly, for the evidence buffer). Its actual use in the worker is minimal, and most of its functions are explicitly NOT used by design. |
| Known risks | Near-zero on its own (no external dependencies, per the Oct 2026 check). The risk is scope creep: adopting it as a convenience import and then using `YAMLInventory` or `load_credentials` because they are there would violate the inventory-per-job and pipe-only-credential rules. If adopted, its use is limited to `write_file`-style helpers, and the forbidden functions are named in the Step 16 brief. |
| Proposed pin | `nornir-utils==0.3.0` — PROPOSED, low priority; deferrable (the worker can live without it). |

### 2.10 Related, not proposed

- **`nornir-jinja2` 1.0.0** (3 Aug 2026, David Barroso): tasks that render Jinja2 templates inside Nornir. NOT proposed — rendering in Molecule is the worker's `plan.render` capability under Core's whitelist (§12 of the Relay Design doc), not a Nornir task that renders a template file. If Step 16 finds a use, it needs its own review.
- **`textfsm` 2.1.0 / `ntc-templates` 9.3.0**: output parsers, pulled in transitively by Netmiko/NAPALM. Not separately pinned (they arrive with their parents), but Step 16 must record their resolved versions in the `pip freeze` and note that `textfsm`'s last release was April 2025 (per the Oct 2026 check) — a slow-moving parser library whose template set (`ntc-templates`, active) matters more than the parser itself.

## 3. The resolved tree (what Step 16 must record)

The per-package pins above resolve to a tree Step 16 must
capture exactly (`pip freeze` + hashes) before the worker
ships. The shape, as known today (NOT a resolved lockfile —
no install was run for this review):

- Direct: `nornir`, `netmiko`, `nornir-netmiko`,
  `napalm`, `nornir-napalm`, `Jinja2`, `paramiko`,
  `ncclient`, `nornir-utils` (if approved).
- Transitive of note: `pyyaml`, `scp`, `pyserial`,
  `textfsm`, `ntc-templates`, `bcrypt`, `cryptography`,
  `pynacl`, `invoke`, `junos-eznc`, `lxml`, `netaddr`,
  `netutils`, `pyeapi`, `requests`, `ttp`, `ttp-templates`,
  `markupsafe`, `typing-extensions` — plus whatever else
  `pip` resolves. **Every transitive package with a
  non-permissive licence, a compiled binary, or a network
  capability must be named in the Step 16 lockfile review.**
  `requests` (HTTP client) and `cryptography`/`lxml`
  (compiled) are the three to watch.
- **No package in this tree is approved by this document.**
  The tree is a proposal for the per-package approvals.

## 4. Known vulnerabilities (checked 2026-12-02; OSV check completed 2026-12-02, Step 16)

| Package | Advisory | Status |
|---|---|---|
| `paramiko` < 5.0.0 | CVE-2026-44405 (LOW, 6 May 2026, SHA-1 data-integrity) | Fixed in 5.0.0. Pin ≥ 5.0.0 is mandatory (§2.6). |
| `paramiko` ≥ 5.0.0 | (OX.Radar data, checked in the same pass) | No known vulnerabilities in 5.0.0+ in that dataset. Re-check at implementation — a new CVE between this review and Step 16 changes the pin. |

### 4.1 OSV advisory check — four DIRECT pins (Step 16, 2026-12-02)

Queried the OSV API (`POST https://api.osv.dev/v1/querybatch`,
read-only, no install) for the exact pinned versions on 2026-12-02.
Result: **zero advisories for all four pins.**

| Package (pin) | OSV result 2026-12-02 |
|---|---|
| `nornir` 3.6.1 | No vulnerabilities returned |
| `netmiko` 4.8.0 | No vulnerabilities returned |
| `nornir-netmiko` 1.1.0 | No vulnerabilities returned |
| `paramiko` 5.1.0 | No vulnerabilities returned |

This direct-pin check was the pre-install gate. The full-tree
check the paragraph below used to require was run after the pin
decision (see §4.3): all 20 resolved packages, zero advisories.
An advisory database check is a point-in-time result, not a clean
bill of health for all time — a new advisory between this check
and a later install changes the picture, and the lockfile must be
re-checked then.

### 4.3 Resolved tree + full-tree OSV check (Step 16, 2026-12-02)

After the user's 2026-12-02 pin decision (`nornir-netmiko`
1.1.0), the tree was installed in a venv and resolved exactly.
The hash-pinned lockfile is `relay/requirements-relay.lock`
(generated with pip-compile 7.7.0 on CPython 3.13.18 — the exact
Docker interpreter). The resolved tree is 20 packages (the
expected 21st name, `typing-extensions`, resolves only on
Python < 3.11, so it is absent on 3.12/3.13):

| Package | Resolved version | Licence (installed METADATA) |
|---|---|---|
| `bcrypt` | 5.1.0 | Apache-2.0 |
| `cffi` | 2.1.1 | MIT-0 |
| `cryptography` | 51.0.0 | Apache-2.0 OR BSD-3-Clause |
| `invoke` | 3.0.3 | BSD-2-Clause |
| `markdown-it-py` | 4.3.0 | — (no licence declared in installed METADATA) |
| `mdurl` | 0.1.2 | — (no licence declared in installed METADATA) |
| `netmiko` | 4.8.0 | MIT |
| `nornir` | 3.6.1 | Apache-2.0 |
| `nornir-netmiko` | 1.1.0 | Apache-2.0 |
| `ntc-templates` | 9.4.1 | Apache-2.0 |
| `paramiko` | 5.1.0 | LGPL-2.1 |
| `pycparser` | 3.12 | BSD-3-Clause |
| `pygments` | 2.21.0 | BSD-2-Clause |
| `pynacl` | 1.6.2 | Apache-2.0 |
| `pyserial` | 3.5 | BSD |
| `pyyaml` | 6.0.4 | MIT |
| `rich` | 15.0.0 | MIT |
| `ruamel-yaml` | 0.19.1 | MIT |
| `scp` | 0.16.2 | LGPL-2.1-or-later |
| `textfsm` | 2.1.1 | Apache-2.0 |

Licence column is the installed distribution METADATA as read
2026-12-02; the two copyleft-family licences (`paramiko`
LGPL-2.1, `scp` LGPL-2.1-or-later) are the only ones needing a
written position beyond "permissive, include the text" (§2.6
checklist, applied in kind to `scp`; both licence texts are
copied into the Docker image at `/app/licenses/`).

Full-tree OSV check: the same OSV `v1/querybatch` query was run
2026-12-02 for all 20 resolved package versions. Result: **zero
advisories in the whole resolved tree.** The install was then
proven from the lockfile itself (`pip install --require-hashes
-r relay/requirements-relay.lock` in a fresh CPython 3.13.18
venv — succeeds, freeze identical), and the worker pytest suite
on that installed tree is **80 passed, 3 skipped** (the 3 skips
are the live-target tests, which need a real SSH host / Drones
router; the 9 + 3 tests that were blocked on the pin hold now
run against the real libraries and pass).

### 4.2 Expected transitive tree (from the pins — constraints, not a lockfile)

The install HAS now been run (pin decided 2026-12-02; see §4.3
for the resolved tree and lockfile). The tree below is retained
as the EXPECTED tree read from PyPI `Requires-Dist` metadata on
2026-12-02: every package listed with its version CONSTRAINT as
declared by its parent. The exact resolved versions (and hashes)
are in `relay/requirements-relay.lock`. Nothing here is a pin.

Direct (the four pins):

- `nornir==3.6.1` → `ruamel-yaml>=0.17`
- `netmiko==4.8.0` → `ntc-templates>=3.1.0`, `paramiko>=3.5.1`,
  `pyserial>=3.3`, `pyyaml>=6.0.2`, `rich>=13.8`, `scp>=0.13.6`,
  `textfsm>=1.1.3`
- `nornir-netmiko==1.1.0` → `netmiko>=4.8.0`, `nornir>=3.5.0` (unchanged from 1.0.1; PyPI metadata verified 2026-12-02)
- `paramiko==5.1.0` → `bcrypt>=3.2`, `cryptography>=3.3`,
  `invoke>=2.0`, `pynacl>=1.5`

Second level (constraints as declared by each parent):

- `ntc-templates` → `textfsm>=1.1.0`
- `scp` → `paramiko`
- `rich` → `markdown-it-py>=2.2.0`, `pygments>=2.13.0,<3.0.0`
- `markdown-it-py` → `mdurl~=0.1`
- `cryptography` → `cffi>=2.0.0` (CPython),
  `typing-extensions>=4.13.2` (Python < 3.11 only)
- `pynacl` → `cffi>=2.0.0`
- `cffi` → `pycparser`
- `bcrypt`, `invoke`, `ruamel-yaml`, `pyserial`, `pyyaml`,
  `textfsm` → no runtime dependencies declared

Full expected set (direct + transitive, 21 names):
`nornir`, `netmiko`, `nornir-netmiko`, `paramiko`, `ruamel-yaml`,
`ntc-templates`, `pyserial`, `pyyaml`, `rich`, `scp`, `textfsm`,
`bcrypt`, `cryptography`, `invoke`, `pynacl`, `markdown-it-py`,
`pygments`, `mdurl`, `cffi`, `pycparser`, `typing-extensions`
(`typing-extensions` only on Python < 3.11, so 20 packages resolve
on Python ≥ 3.11).

Licence flags in this tree (for the lockfile review): `scp` is
**LGPL-2.1-or-later** — the second copyleft-family licence in the
tree after `paramiko` (LGPL-2.1, §2.6). The §2.6 LGPL obligations
checklist (licence text in the image, source availability via the
sdist reference, replaceability, no further restrictions,
unmodified-shipment rule) applies in kind to `scp`. Compiled
(native-code) transitives: `cryptography`, `cffi`, `pycparser`
(`bcrypt` ships a compiled wheel too). `requests` does NOT appear
in this tree — it arrives only with NAPALM (§2.4), which is not a
Step 16 dependency, so the Step 16 worker has no HTTP client in
its tree.

## 5. Licence summary (checked 2026-12-02)

| Package | Licence | Compatible? |
|---|---|---|
| `nornir` 3.6.1 | Apache-2.0 | Yes |
| `netmiko` 4.8.0 | MIT | Yes |
| `napalm` 5.2.0 | Apache-2.0 | Yes |
| `Jinja2` 3.1.6 | BSD-3-Clause | Yes |
| `paramiko` 5.1.0 | **LGPL-2.1** | Yes, with the LGPL record (§2.6) — the only copyleft-family licence here |
| `ncclient` 0.7.1 | Apache-2.0 | Yes |
| `nornir-netmiko` 1.1.0 | Apache-2.0 (verified 2026-12-02 via PyPI) | Yes — staleness flag RESOLVED by the 1.1.0 release (29 Nov 2026) |
| `nornir-napalm` 0.6.0 | NOT VERIFIED | Cannot say — re-check |
| `nornir-utils` 0.3.0 | NOT VERIFIED | Cannot say — re-check |
| `scrapli` / `scrapli2` / `nornir-scrapli` | NOT VERIFIED | Deferred in any case (§2.8) |

No GPL, no AGPL, no SSPL, no Elastic Licence in the proposed
set. The LGPL-2.1 (`paramiko`) is the only licence that needs
a written position beyond "permissive, include the text".

## 6. Python-choice costs, honestly (v4 plan §7.8)

The v4 plan's §7.8 named the costs of choosing Python. They
are real, and this review records them with the mitigations
rather than waving them away.

| Cost | What it means | Mitigation (designed, not promised) |
|---|---|---|
| Secrets in memory | Python strings cannot be reliably zeroized; a credential in worker memory is extractable during the job window. | Accepted residual risk (Threat Model T5): short-lived, job-scoped, pipe-only, no core dumps, per-target sub-processes as a possible further shortening (OPEN-15-T5). |
| Library logging | Netmiko/Paramiko log verbosely and can leak credentials. | Loggers to `CRITICAL` + a single scrubbing handler + the secret-canary test (Relay Design §8). |
| pip supply chain | PyPI packages can be compromised (the Nov 2026 `agent-framework` 1.26.1/1.26.2 incident — malicious releases live for ~45 minutes, exfiltrating secrets — is the current cautionary tale, reported Nov 2026). A compromised release in this tree would run inside the worker with device credentials in memory. | Exact pins + hash-pinned lockfile (`pip freeze` + hashes, verified at install); install from a pinned lockfile only, never `pip install <name>` unpinned; advisory check before ship (§4); the worker's blast radius is bounded by design (one job, one target list, Core-validated). No mitigation makes a supply-chain compromise impossible — the lockfile makes it detectable and the blast radius makes it bounded. |
| Python as a runtime requirement | Automation features need a Python interpreter + a venv on the host (P1). A host without Python gets no automation, honestly reported as `relay-runtime-not-installed`. | The Packaging doc (OPEN-P2) decides how the interpreter is provided (venv on first run vs. bundled interpreter vs. system Python); the requirement is scoped to automation features only — AAA/ITSM/events/search never need it. |
| Packaging | The Electron app must ship or provision a Python runtime + ~50 packages (NAPALM's tree) alongside a Rust binary and an Electron shell. | The Packaging doc's recommendation (bundled interpreter, §5 there); the venv is a data-dir artifact, not part of the app bundle's code. |
| Mixed-language ops | Two runtimes (Rust + Python), two dependency stories (Cargo + pip), two log streams, two failure modes. An operator debugging a failed job must look in two places. | One agent contract (Relay Design §1): the worker speaks one protocol, logs one way (redacted, to stderr, drained by the parent), and its failures map to Core's six failure kinds (§9). The operator sees one job, one failure kind, one evidence trail — the two runtimes are an implementation detail, not two products. |

## 7. Decision-record table (PROPOSED — awaiting the user's approval)

Each row is one approval the user must give. Approving the
step does not approve the packages; approving one package
does not approve the others.

| # | Package | Proposed pin | Licence (checked 2026-12-02) | Recommendation | Approval needed |
|---|---|---|---|---|---|
| P3-a | `nornir` | ==3.6.1 | Apache-2.0 | Approve — the runner | User (P3) |
| P3-b | `netmiko` | ==4.8.0 | MIT | Approve — the CLI driver | User (P3) |
| P3-c | `nornir-netmiko` | ==1.1.0 | Apache-2.0 (verified 2026-12-02 via PyPI) | APPROVED 2026-12-02 — user decision amending the 1.0.1 pin to 1.1.0 (released 2026-11-29; requires netmiko>=4.8.0 + nornir>=3.5.0, py ≥3.11). Staleness flag resolved by the 1.1.0 release. | User (P3) |
| P3-d | `napalm` | ==5.2.0 | Apache-2.0 | Approve — the vendor-neutral layer (or defer to the second platform, §2.4) | User (P3) |
| P3-e | `nornir-napalm` | ==0.6.0 | NOT VERIFIED | Approve (licence re-check first) | User (P3) |
| P3-f | `Jinja2` | ==3.1.6 | BSD-3-Clause | Approve — the renderer | User (P3) |
| P3-g | `paramiko` | ==5.1.0 (min 5.0.0) | LGPL-2.1 | Approve with the LGPL record (§2.6) | User (P3) |
| P3-h | `ncclient` | ==0.7.1 | Apache-2.0 | Approve — NETCONF | User (P3) |
| P3-i | `nornir-utils` | ==0.3.0 | NOT VERIFIED | Approve (low priority) or defer — the worker can live without it | User (P3) |
| P4 | `scrapli` / `scrapli2` / `nornir-scrapli` | None | NOT VERIFIED | **DEFER** — re-evaluate after the 2.0 transition stabilises (§2.8) | User (P4) |

**Conditions that apply at approval time (for every row):**
(a) re-verify the latest version, the licence, and the
advisories for the exact pinned version; (b) record the
resolved `pip freeze` + hashes; (c) confirm the licence
sign-off in this doc's §5 table (including the LGPL-2.1
record for `paramiko` and the licence re-checks for the four
NOT VERIFIED rows); (d) confirm the build prerequisites for
the compiled transitives (`cryptography`, `lxml`) on the
project's build hosts.

## 8. Sources (checked 2026-12-02)

- PyPI — `nornir` 3.6.1 (30 Oct 2026), 3.6.0 (2 Aug 2026):
  https://pypi.org/project/nornir/3.6.1/
- PyPI — `netmiko` 4.8.0 (21 Sep 2026):
  https://pypi.org/project/netmiko/
- PyPI — `napalm` 5.2.0 (27 Jul 2026), release history:
  https://pypi.org/project/napalm/
- PyPI — `nornir-scrapli` / `nornir_scrapli` release list
  (2026.10.13; 2025.1.30, 30 Jan 2025):
  https://pypi.org/project/nornir-scrapli/ (release history)
- PyPI — `scrapli` 2.0.0a3/a5 + CalVer releases 2026.11.12;
  `scrapli2` 2.0.4 (12 Nov 2026), 2.0.0 (3 Oct 2026):
  https://pypi.org/project/scrapli/2.0.0a3/,
  https://pypi.org/project/scrapli2/2.0.0rc9/
- PyPI — `paramiko` changelog (5.1.0, 5.0.1 — 17 Oct 2026;
  5.0.0 — 9 May 2026): https://www.paramiko.org/_sources/changelog.rst.txt
- FreshPorts — `py-napalm` 5.2.0 (Apache-2.0), `py-ncclient`
  0.7.0/0.7.1 (Apache-2.0), `py-Jinja2` 3.1.6 (BSD-3-Clause):
  https://www.freshports.org/net-mgmt/py-napalm,
  https://www.freshports.org/net-mgmt/py-ncclient/
- rconfig — Nornir guide (verified 4 Oct 2026, PyPI +
  nornir.tech): plugin table (`nornir-netmiko` 1.0.1,
  7 Dec 2023; `nornir_napalm` 0.6.0, `nornir-scrapli`
  2025.1.30, `nornir-utils` 0.3.0, `nornir_jinja2` 1.0.0,
  all 3 Aug 2026; `nornir-scrapli` import failure with
  `scrapli` 2026.10.3): https://www.rconfig.com/nornir
- smenode-labs — Network Automation Tools Compared
  (versions/licences from PyPI, 2026-10-22):
  https://smenode-labs.com/blog/network-automation-tools/
- codezup — Network Automation with Python (checked PyPI +
  GitHub, 7 Oct 2026; `pip` resolved Paramiko 5.0.0 with
  Netmiko 4.8.0): https://codezup.com/an-introduction-to-network-automation-with-python/
- Ryan Thomas Huff — Netmiko vs NAPALM vs Nornir (checked
  PyPI, 17 Nov 2026: Netmiko 4.8.0, NAPALM 5.2.0, Nornir
  3.6.1, nornir-netmiko 1.0.1, nornir-napalm 0.6.0,
  nornir-utils 0.3.0): https://ryanthomashuff.com/netmiko-vs-napalm-vs-nornir/
- inspect.software — `napalm` health 83/100 (17 Nov 2026);
  `paramiko` 5.1.0 (24 Oct 2026), 103M downloads/month.
- OX.Radar — `paramiko` vulnerabilities (CVE-2026-44405,
  fixed in 5.0.0; no known vulnerabilities in 5.0.0+).
- OSTIF / Quarkslab — Paramiko security audit (Nov 2025).
- Snyk Advisor — `nornir-scrapli` (2025.1.30, "Inactive").
- NORFAB changelog — `nornir-scrapli` 2025.1.30 → 2026.10.13.
