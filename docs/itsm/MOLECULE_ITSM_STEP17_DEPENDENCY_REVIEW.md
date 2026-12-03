# Molecule ITSM — Step 17 Dependency Review: `textfsm` + `ntc-templates`

**Status: APPROVED — both packages, 2026-12-03 13:59 IST.**
The user approved both pins exactly as reviewed: `textfsm==2.1.1`
and `ntc-templates==9.4.1`. The install/commit gate is lifted for
these two pins only; the hash-locked lockfile install proceeds per
this review. Conditions that stand: re-verify the latest version,
licence and advisories at implementation time — a newer release or
a new advisory re-opens the pin. Jinja2 and NAPALM are NOT approved
and are not in this step; they get their own per-dependency reviews
later. Prior status (before approval): REVIEW ONLY — NOT APPROVED,
NOT INSTALLED (beyond the verification venvs below). 2026-12-03.
Nothing in this document approved either package on its own. Each
package needed a separate per-package user approval before Step 17
could use it, under the project rule "no dependency without user
approval" (one approval per dependency — the Dependency &
Licence Audit doc §6 rule 1; Step 17 Checks Design §7.2,
§14 entry criteria). This document is the review that
approval was decided from. The lockfile changes recorded
in §3 were generated and verified in scratch venvs as part of
this review; they were not an approval, and the coordinator
commits them only after the user's per-package decisions.

**How the versions below were checked.** Each version, licence
and advisory claim was checked live on 2026-12-03 against
PyPI's JSON API (`https://pypi.org/pypi/<name>/json`, read
2026-12-03 ~06:28 UTC — the page's own crawl stamp) and
against the installed distribution METADATA of a fresh install
from the regenerated lockfile. The Step 17 design doc's
numbers were NOT trusted — every figure below is a fresh
check, and where a check could not confirm a claim it is
marked **NOT VERIFIED** rather than asserted. A "checked
2026-12-03" version will move: Step 17 implementation must
re-verify the latest version, the licence, and the security
advisories for the exact pinned version at implementation
time (the same rule as the Step 15 review's header).

**Pattern note.** The Step 15 review file is
`docs/itsm/MOLECULE_ITSM_PYTHON_DEPENDENCY_REVIEW.md` (not
`MOLECULE_ITSM_STEP15_PYTHON_DEPENDENCY_REVIEW.md` as the
Step 17 brief named it). This document follows that file's
structure (§1 needs, §2 per-package tables, §3 resolved
tree, §4 vulnerabilities/OSV, §5 licence summary, §6 costs
honestly, §7 decision table, §8 sources).

**Scope.** Exactly two packages, the Step 17 TextFSM pair
(Checks Design §7.2): the parser library and the community
template library. Jinja2 and NAPALM are Step 17 dependencies
too, but they are NOT in scope here — they get their own
per-dependency reviews and are not installed, pinned, or
modified by this review. No other file was modified: the
only repo changes are this document,
`relay/requirements-relay.txt` (two pins added), and
`relay/requirements-relay.lock` (regenerated, §3).

## 1. What the worker needs (and therefore what is reviewed)

| Need | Package(s) that fill it |
|---|---|
| Parse semi-structured CLI output into rows, in the Python Relay worker (Checks Design §7.1 — the Rust engine never parses CLI text) | `textfsm` |
| Starting template set for common commands, curated to a subset at Step 17 (Checks Design §7.2 — Molecule takes a curated subset, pinned to one version, not the whole library blindly) | `ntc-templates` |

## 2. Per-package review

### 2.1 `textfsm` — the parser library

| | |
|---|---|
| Checked version | **2.1.1** (released 10 Nov 2026, PyPI — wheel + sdist uploaded 2026-11-10T07:42 UTC; the current latest release, not yanked). The Step 15 review's note ("last release April 2025", `textfsm` 2.1.0) is superseded: 2.1.0 was 17 Apr 2025, 2.1.1 followed 10 Nov 2026. VireoNet pins `textfsm>=1.1`; Molecule pins exactly. |
| Licence | **Apache-2.0** — verified twice. (1) PyPI metadata for 2.1.1: `license` field `"Apache License, Version 2.0"`, classifier `License :: OSI Approved :: Apache Software License`, `license_files` `LICENSE.txt` + `COPYING`. (2) Installed distribution METADATA from the fresh lockfile install: same licence string and classifier. Compatible with the project's MIT/Apache family. **Not copyleft.** No LGPL-style obligations (contrast `paramiko` LGPL-2.1, Step 15 review §2.6). |
| Maintenance | Slow-moving, Google-maintained (maintainer `Google`, `textfsm-dev@googlegroups.com`). Release cadence: 1.1.3 (Jul 2022) → 2.1.0 (Apr 2025) → 2.1.1 (Nov 2026). A slow cadence is expected for a stable parser — the template set (`ntc-templates`, §2.2) moves faster than the parser itself. No pre-release line exists; 2.1.1 is the stable latest. `requires_python`: none declared; `requires_dist`: none (no runtime dependencies at all). |
| What it is for in Molecule | The worker-side parser (Checks Design §7.1, §7.5): the worker collects raw output, applies the resolved template, returns parsed rows + raw-output hash. The engine evaluates assertions over rows; it never calls TextFSM. |
| Transitive deps of note | None. Pure-Python, zero runtime dependencies — the smallest footprint in the Relay tree. |
| Known risks | (a) **Recency:** 2.1.1 is 23 days old at this review (10 Nov → 3 Dec 2026). It is the version Step 16's lock already resolved transitively (see §3), so it is not new to the tree, but a 23-day-old release has had little soak time. The mitigation is the pin itself: the lockfile hashes the exact artifacts, and any defect is caught by the Step 17 parse tests, not by a floating range. (b) TextFSM templates are data with capture semantics — the parser is safe, but a template that captures secret material is not; that risk is handled by the Checks Design §7.4 publish-time validation and the secret-canary test, not by the library choice. |
| Proposed pin (for approval) | `textfsm==2.1.1` — exact pin, not a range. Re-verify at implementation. |

### 2.2 `ntc-templates` — the community template library

| | |
|---|---|
| Checked version | **9.4.1** (released 1 Dec 2026, PyPI — wheel + sdist uploaded 2026-12-01T17:57 UTC; the current latest release, not yanked). VireoNet pins `ntc-templates>=5`; Molecule pins exactly. |
| Licence | **Apache-2.0** — verified twice. (1) PyPI metadata for 9.4.1: `license` field `"Apache-2.0"`, classifier `License :: OSI Approved :: Apache Software License`. (2) Installed distribution METADATA from the fresh lockfile install: same licence string and classifier. Compatible with the project's MIT/Apache family. **Not copyleft.** No LGPL-style obligations. The design doc's "Apache-2.0 per VireoNet's `pyproject.toml`" claim is confirmed against PyPI, not taken on trust. |
| Maintenance | Actively maintained by Network to Code. 9.4.1 is **2 days old** at this review (1 Dec → 3 Dec 2026) — the freshest pin in the Relay tree. That is a freshness flag, not a blocker: the release is the version Step 16's lock already resolved transitively two days later (see §3), and the lockfile hashes the exact artifacts. Re-check at implementation: if a 9.4.2 (or a yank) lands before Step 17 starts, the pin must be re-reviewed, not silently bumped. Python `>=3.10,<4.0` — satisfied by the Docker interpreter (CPython 3.13.18). |
| What it is for in Molecule | The starting template set for common commands (Checks Design §7.2, §7.3): the built-in scope of the template-resolution order (device > group > global > built-in). Molecule takes a **curated subset** for the commands its check packs need, reviewed template by template at Step 17; a template that captures secret material is excluded at review time. Pinning the library does not adopt every template. |
| Transitive deps of note | Exactly one, declared in PyPI `requires_dist`: **`textfsm>=1.1.0`**. The two pins resolve together: `textfsm==2.1.1` satisfies `>=1.1.0`, and `netmiko==4.8.0`'s `textfsm>=1.1.3` is satisfied too. Verified by the regenerated lockfile (§3) — no conflict, no version moved. |
| Content check | The installed 9.4.1 wheel contains **980 `.textfsm` template files** under `ntc_templates/templates/` (counted in the verification venv, 2026-12-03). The design doc's "~1000 templates" is approximately right; the exact count is 980. |
| Known risks | (a) **Freshness:** 9.4.1 is 2 days old — same soak-time note as §2.1, same mitigation (exact pin + hashed lockfile + Step 17 template-by-template curation). (b) **Template quality varies:** community templates are contributed per command/platform; a template can mis-parse a vendor's output variant or capture more than the check needs. That is why the design takes a curated subset with per-template review (§7.2), envelope hashing (§7.5), and the regression rule for overrides (§7.6) — the library is a starting point, not a trust blanket. (c) **Template sprawl** (design §16): the coverage view and staleness flag are the controls; no hard cap is proposed yet. |
| Proposed pin (for approval) | `ntc-templates==9.4.1` — exact pin, not a range. Re-verify at implementation. |

## 3. The resolved tree (what Step 17 records)

### 3.1 The two pins were already the resolved versions

Both packages were already in the Step 16 resolved tree as
transitive dependencies of `netmiko` (`netmiko==4.8.0` declares
`ntc-templates>=3.1.0` and `textfsm>=1.1.3`; `ntc-templates`
declares `textfsm>=1.1.0`). The Step 16 lock (generated
2026-12-02, one day after `ntc-templates` 9.4.1's release)
already resolved `textfsm==2.1.1` and `ntc-templates==9.4.1`.
Promoting them to direct pins therefore changes **no
resolved version and no hash** — the resolution is a
promotion, not an upgrade. This was verified, not assumed:
the regenerated lockfile was diffed against the Step 16
lockfile (see §3.2).

### 3.2 Regeneration (2026-12-03)

- `relay/requirements-relay.txt`: the four Step 16 pins
  unchanged (`nornir==3.6.1`, `netmiko==4.8.0`,
  `nornir-netmiko==1.1.0`, `paramiko==5.1.0`); two lines
  added, `textfsm==2.1.1` and `ntc-templates==9.4.1`.
- Lockfile regenerated with the same command shape Step 16
  used, on the same interpreter:
  `pip-compile --allow-unsafe --generate-hashes
  --output-file=relay/requirements-relay.lock
  relay/requirements-relay.txt`, with pip-compile 7.7.0 on
  CPython 3.13.18 — the exact Docker interpreter
  (python-build-standalone 20261110, downloaded fresh for
  this review; the sandbox venv at
  `~/workspace/mol-step16-venv` is Python 3.12.3 and was
  NOT used for generation and NOT modified — read only).
  The lockfile's own header records the generation date,
  tool, and interpreter, as Step 16's did.
- Diff vs the Step 16 lockfile: **only three changes** —
  (1) the header (date 2026-12-02 → 2026-12-03, Step 17
  note); (2) `ntc-templates`' `# via` line gains `-r
  relay/requirements-relay.txt` (now direct + via netmiko);
  (3) `textfsm`'s `# via` line gains `-r
  relay/requirements-relay.txt` (now direct + via netmiko +
  via ntc-templates). **Every version and every hash is
  byte-identical to the Step 16 lock.** No package was
  added, removed, upgraded, or downgraded. The tree is
  still **20 packages**.
- The four Step 16 pins are unchanged in the lockfile:
  `nornir==3.6.1`, `netmiko==4.8.0`,
  `nornir-netmiko==1.1.0`, `paramiko==5.1.0` (same
  versions, same hashes as Step 16).

### 3.3 Resolved tree (20 packages, from the regenerated lockfile)

| Package | Resolved version | Licence (installed METADATA, Step 15 review §4.3 — unchanged, no version moved) |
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

The licence column is carried over from the Step 15 review
§4.3 because no version moved — re-reading installed
METADATA for all 20 was not repeated; the two packages in
scope were re-verified (§2.1, §2.2). The two copyleft-family
licences in the tree are unchanged (`paramiko` LGPL-2.1,
`scp` LGPL-2.1-or-later); neither new package adds a
copyleft licence. `requests` still does NOT appear in this
tree (it arrives only with NAPALM, which is not a Step 17
dependency here), so the worker still has no HTTP client.

### 3.4 Install verification (2026-12-03, scratch venvs — not the Step 16 venv)

- Fresh venv on CPython 3.13.18 (the python-build-standalone
  interpreter): `pip install --require-hashes -r
  relay/requirements-relay.lock` **succeeds**. `pip freeze`
  is identical to the lockfile's 20 packages (modulo
  `pip`'s `PyNaCl`/`ruamel.yaml` capitalisation).
- `import textfsm` reports **2.1.1**; `import
  ntc_templates` reports **9.4.1** (both the pinned
  versions).
- Parse smoke test (same venv): `ntc_templates.parse.
  parse_output(platform="cisco_ios", command="show
  version", ...)` on a realistic IOS `show version`
  sample returns one row with `version == "15.0(2)SE11"`,
  `hostname == "switch"`, `hardware == ["WS-C3560-24PS"]`,
  `serial == ["FOC1234A5B6"]`. The parser + template set
  work together at the pinned versions.
- Worker pytest suite on the installed tree (pytest
  installed into the scratch venv only — pytest is not in
  the lockfile): **83 passed, 3 skipped** (the 3 skips are
  the live-target tests, as in Step 16). Same result as the
  Step 16 fix verification (83/3).
- Jinja2 and NAPALM were NOT installed and do not appear in
  the tree — as instructed for this step.

## 4. Known vulnerabilities (checked 2026-12-03; OSV check completed 2026-12-03)

Method: OSV API `POST https://api.osv.dev/v1/querybatch`
(read-only, no install), for the exact pinned versions —
the same method as the Step 15 review §4.1/§4.3. PyPI's
own `vulnerabilities` field was also read for both
packages (both `[]`).

### 4.1 OSV advisory check — the two direct pins

| Package (pin) | OSV result 2026-12-03 |
|---|---|
| `textfsm` 2.1.1 | No vulnerabilities returned |
| `ntc-templates` 9.4.1 | No vulnerabilities returned |

### 4.2 Full-tree OSV check — all 20 resolved versions

The same OSV `v1/querybatch` query was run 2026-12-03
for all 20 resolved package versions in the regenerated
lockfile. Result: **zero advisories in the whole resolved
tree.** (The tree is unchanged from Step 16, so this
re-confirms the Step 16 result of 2026-12-02 rather than
establishing a new tree.)

An advisory database check is a point-in-time result, not
a clean bill of health for all time — a new advisory
between this check and a later install changes the
picture, and the lockfile must be re-checked then. This
matters more than usual here because both pins are days
old: an advisory filed against 2.1.1 or 9.4.1 after
2026-12-03 would not appear above.

## 5. Licence summary (checked 2026-12-03)

| Package | Licence | Compatible? |
|---|---|---|
| `textfsm` 2.1.1 | Apache-2.0 (PyPI + installed METADATA) | Yes |
| `ntc-templates` 9.4.1 | Apache-2.0 (PyPI + installed METADATA) | Yes |

No GPL, no AGPL, no SSPL, no Elastic Licence, no LGPL in
either new package. Neither package is copyleft, so there
are no LGPL-style obligations to record for them (contrast
`paramiko` LGPL-2.1 and `scp` LGPL-2.1-or-later, whose
obligations checklist from the Step 15 review §2.6 already
applies and is unchanged by this review — the Dockerfile
already copies both licence texts into the image at
`/app/licenses/`). For these two packages the only
licence obligation is the permissive one: include the
Apache-2.0 text. `textfsm` ships `LICENSE.txt` + `COPYING`
in its distribution; `ntc-templates` declares Apache-2.0
in its metadata (no `License-File` entry in the installed
METADATA — the licence text is in the project's repo, not
in the wheel metadata).

Source availability (for the record, same pattern as the
Step 15 review §2.6 L2): the exact source distributions
used, with SHA-256:

- `textfsm==2.1.1` sdist:
  `https://files.pythonhosted.org/packages/45/a8/9054aeb5fb36c6e7658e7ada494a7248dc5426898715d5513cdc5ebc5509/textfsm-2.1.1.tar.gz`
  — sha256 `78243c7dfd1848ddaf53602fb3634773d64002224077eea2c59239a90ca95c55`
- `ntc-templates==9.4.1` sdist:
  `https://files.pythonhosted.org/packages/5a/63/94d67fd2feefe215e8b5b58e4b1a9946aa3f678f8f7e27d8a917a1641810/ntc_templates-9.4.1.tar.gz`
  — sha256 `d0c9f54769f6c3bf14fcb649b05968cc2d5e254a47a7a2168bcba497ffa20b9b`

Both sdists are also hash-pinned in the lockfile (the
lockfile pins the wheel + sdist hashes for each package).

## 6. Python-choice costs, honestly (carried from the Step 15 review §6)

The costs named there still apply and are not repeated in
full. Two are directly relevant to this pair:

| Cost | What it means here |
|---|---|
| pip supply chain | A compromised release in this tree would run inside the worker with device credentials in memory. Mitigation (unchanged): exact pins + hash-pinned lockfile, install from the pinned lockfile only, advisory check before ship (§4). Both pins being days old sharpens this slightly: the window for a malicious release to be noticed is shorter, which is why the hashes in §5 matter — the lockfile pins the exact artifacts reviewed, not "whatever 2.1.1/9.4.1 resolves to later". |
| Template as data | `ntc-templates` ships ~1000 community templates (980 counted, §2.2). A template is code-shaped data that decides what the engine believes about a device. Mitigation is in the design, not the pin: curated subset (§7.2), secret-capture validation (§7.4), envelope hashing (§7.5), regression rule (§7.6). The pin does not bless any individual template. |

## 7. Decision-record table (APPROVED — 2026-12-03 13:59 IST)

Both rows approved by the user, exactly as reviewed. Approving
the step does not approve the packages; approving one package
does not approve the other. (Jinja2 and NAPALM are separate
rows in their own reviews, not here.)

| # | Package | Approved pin | Licence (checked 2026-12-03) | Recommendation | Approval |
|---|---|---|---|---|---|
| S17-a | `textfsm` | ==2.1.1 | Apache-2.0 (PyPI + installed METADATA) | Approve — the parser; zero transitive deps, already the resolved version | **APPROVED 2026-12-03 13:59 IST** |
| S17-b | `ntc-templates` | ==9.4.1 | Apache-2.0 (PyPI + installed METADATA) | Approve — the template library; curated subset only, per design §7.2 | **APPROVED 2026-12-03 13:59 IST** |

**Conditions that apply at approval time (for both rows):**
(a) re-verify the latest version, the licence, and the
advisories for the exact pinned version at Step 17
implementation time (both pins are days old — a newer
release or a new advisory between this review and
implementation re-opens the pin); (b) the resolved
`pip freeze` + hashes are recorded (§3.3, §3.4); (c) the
licence sign-off in §5 is confirmed; (d) the curated
ntc-templates subset is reviewed template by template at
Step 17 (design §7.2) — this approval covers the library
pin, not any individual template, and a template that
captures secret material is excluded at that review.

## 8. Sources (checked 2026-12-03)

- PyPI JSON API — `textfsm` 2.1.1 (released 10 Nov 2026;
  licence "Apache License, Version 2.0"; `requires_dist`
  null; `vulnerabilities` []):
  https://pypi.org/pypi/textfsm/json
- PyPI JSON API — `ntc-templates` 9.4.1 (released 1 Dec
  2026; licence "Apache-2.0"; `requires_dist`
  `["textfsm>=1.1.0"]`; `requires_python` `<4.0,>=3.10`;
  `vulnerabilities` []):
  https://pypi.org/pypi/ntc-templates/json
- PyPI per-version JSON — sdist URLs + SHA-256 (§5):
  https://pypi.org/pypi/textfsm/2.1.1/json,
  https://pypi.org/pypi/ntc-templates/9.4.1/json
- OSV API — `POST https://api.osv.dev/v1/querybatch`
  (two direct pins, then all 20 resolved versions;
  0 advisories throughout): https://api.osv.dev/v1/querybatch
- Step 15 review (pattern + carried licence/OSV
  baselines): `docs/itsm/MOLECULE_ITSM_PYTHON_DEPENDENCY_REVIEW.md`
  (§2.6 LGPL checklist, §4.1/§4.3 OSV method, §4.3
  resolved-tree licences)
- Step 17 design (§7.2 dependencies, §16 NOT VERIFIED
  notes — the version/licence items this review resolves):
  `docs/itsm/MOLECULE_ITSM_STEP17_CHECKS_DESIGN.md`
- Lockfile generation: pip-compile 7.7.0 on CPython
  3.13.18 (python-build-standalone 20261110), same command
  as Step 16; `Dockerfile.web` relay-runtime stage for the
  interpreter pin and the `--require-hashes` install.
- Installed-tree checks: fresh CPython 3.13.18 venv,
  `pip install --require-hashes -r
  relay/requirements-relay.lock`; `import textfsm` /
  `import ntc_templates` version report; `ntc_templates.
  parse.parse_output` smoke test (cisco_ios `show
  version`); worker pytest suite 83 passed / 3 skipped;
  980 `.textfsm` files counted under
  `ntc_templates/templates/`.
