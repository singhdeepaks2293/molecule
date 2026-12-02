# Molecule ITSM — Step 15 Python Packaging (OPEN-P2)

**Status: RECOMMENDATION ONLY — NOT DECIDED. 2026-12-02.**
This document closes OPEN-P2 as an analysis: how the Python
runtime + the Relay venv are distributed. It recommends one
option. The user decides. Nothing here installs Python, creates
a venv, or changes any packaging config.

**Context (verified):**

- P1 (decided): Python is a required runtime for automation
  features ONLY. AAA/ITSM/events/search work without it.
- Electron packaging: the Packaging Evaluation doc
  (`MOLECULE_ITSM_PACKAGING_EVALUATION.md`, Step 13, D-22)
  recommends **electron-builder v26, Linux-first** (`dir` +
  `AppImage` primary, `rpm` secondary), trialled 2026-12-01
  (305 MB unpacked `dir` build; the Rust engine rides as an
  `extraResources` executable; the bridge needs a
  `process.resourcesPath` lookup before any release).
- The Relay worker needs a CPython interpreter plus the
  pinned packages from the Dependency Review doc (Nornir,
  Netmiko, NAPALM + its ~42 transitive packages, Jinja2,
  Paramiko, ncclient) — including compiled wheels
  (`cryptography`, `lxml`).
- The host in mind is the user's Fedora 42 machine, and the
  Docker web image (one container serving the frontend +
  proxying JSON-RPC to the engine) is a second distribution
  shape that must also work.
- `python-build-standalone` (Astral) is the current standard
  source of relocatable CPython builds: releases are dated
  (e.g. 20261110 shipping CPython 3.14.10, 20261026 shipping
  3.14.10, 20261021 shipping 3.15.1/3.14.9/3.13.17); `uv`
  consumes them and hash-checks them against a list compiled
  into `uv` itself. Checked 2026-12-02 (uv changelog +
  python-build-standalone docs).

## 1. The three options

### Option A — venv created on first run (system Python)

- **How:** on first launch (or on first automation use), the
  app finds a system Python (`python3` on PATH, ≥ 3.10),
  creates a venv under the data dir
  (`<data-dir>/relay-venv/`), and `pip install`s the pinned
  lockfile into it. If no suitable system Python exists, the
  Relay reports `relay-runtime-not-installed` honestly.
- **Pros:** smallest app bundle (no interpreter shipped);
  uses the host's Python (which the user's Fedora host almost
  certainly has); the venv is a normal, inspectable Python
  environment an operator can debug with ordinary tools.
- **Cons:** depends on the host: the system Python's version
  varies (Fedora 42 ships a recent CPython, but "recent" is
  not a pin — 3.13 vs 3.14 changes wheel availability for
  `cryptography`/`lxml`); needs network at first run (pip
  install) — an offline-first product that cannot provision
  its automation runtime offline is a contradiction on first
  run, even if later runs are offline; a system-Python upgrade
  (dnf update) can break the venv (the venv's base interpreter
  moves under it); pip's resolver runs as the app user at
  first run, which is a supply-chain moment with no lockfile
  verification unless the installer verifies hashes (it must
  — see §4).
- **Verdict:** viable, but the weakest on determinism and on
  the offline-first promise.

### Option B — bundled interpreter (RECOMMENDED)

- **How:** the app ships a **pinned
  `python-build-standalone` release** (one per platform,
  `install_only_stripped` flavour) as an `extraResources`
  artifact next to the Rust engine binary — the same
  mechanism the Packaging Evaluation already uses for the
  engine (`extraResources`, real executable files outside
  `app.asar`). At build time, the pinned release is
  downloaded, SHA-256-verified against the release's
  `SHA256SUMS`, and laid into the package. At first run, the
  app creates the Relay venv FROM the bundled interpreter
  (never from the system Python) and installs the pinned
  lockfile into it — or, better, the venv is pre-built at
  package time (wheels installed into the bundled
  interpreter's site-packages during the build) so first run
  needs no network at all.
- **Pros:** deterministic — every install runs the exact same
  interpreter + the exact same packages, verified by hash;
  offline-first holds on first run (no pip install at
  runtime if the venv is pre-built); no dependence on the
  host's Python (a host with no Python, or Python 3.9, still
  gets automation); the interpreter is relocatable and
  version-pinned, so a host upgrade cannot break it; the
  same artifact ships in the Electron package and in the
  Docker image (§5), so the two distribution shapes run the
  same runtime.
- **Cons:** bundle size — a stripped CPython is ~30–45 MB
  plus the venv's wheels (NAPALM's tree is the bulk; the
  total Relay runtime is estimated 150–250 MB, PROPOSED
  figure to measure in Step 16, not a measurement). That
  roughly doubles the 305 MB `dir` build from the Step 13
  trial — a real cost, and the reason this is a user
  decision, not an engineering default. Also: a new supply
  chain to trust (Astral's builds — reputable, used by `uv`,
  Hatch and PDM, hash-verified — but a third-party binary
  all the same, and the hash verification at build time is
  mandatory, not optional). Also: the venv must be built per
  platform at package time (Linux x86-64 first; other
  platforms only when they are targets).
- **Verdict:** the strongest on determinism and on the
  offline-first promise. The size cost is real but bounded
  and visible.

### Option C — system Python, no venv (use the host's packages)

- **How:** the worker runs against the system Python and the
  system/distro packages (`python3-nornir` etc. from dnf),
  with no venv and no pip install.
- **Pros:** smallest footprint; distro packages are signed
  and updated by the OS.
- **Cons:** the distro almost certainly does not carry the
  pinned versions (Fedora's `python3-netmiko`/`python3-napalm`
  versions lag PyPI by months and are not the pinned set);
  the app cannot control the versions, so the "pinned
  lockfile" discipline collapses; a `dnf update` can change
  a library under a running app; the Docker image would need
  a different mechanism anyway (its base image's distro
  packages are a different set). This option trades away the
  one thing the Relay needs most — a known, pinned, verified
  library set.
- **Verdict:** not recommended. Recorded so the user can see
  it was considered and why it was rejected.

## 2. Recommendation: Option B (bundled interpreter)

**Recommend: ship a pinned `python-build-standalone`
interpreter as an `extraResources` artifact, with the Relay
venv pre-built at package time from the pinned lockfile.**

Reasons, in order:

1. **Determinism is a safety property for this component.**
   The Relay executes changes on production devices. The
   interpreter and library versions it runs are part of the
   safety case (the failure-mapping table in the Relay Design
   doc §9 is verified against Netmiko 4.8.0's actual
   exceptions — that verification is meaningless if the
   shipped Netmiko is whatever the host happened to have).
   Only Option B pins the whole stack.
2. **Offline-first holds.** The product's core promise is
   that it works with no network. Option A breaks that
   promise on first run (pip install needs the network, at
   exactly the moment a new user is most likely offline).
   Option B provisions everything at build time.
3. **It composes with the existing packaging decision.**
   electron-builder + `extraResources` already carries the
   Rust engine as a real executable outside `app.asar`; the
   interpreter rides the same mechanism, and the same bridge
   change (OPEN-D22-1, `process.resourcesPath` lookup)
   covers both. No new packager, no new mechanism.
4. **One runtime for both distribution shapes.** The Docker
   web image uses the same bundled interpreter + pre-built
   venv (§5), so the Electron app and the Docker image run
   the same Python. Two shapes, one runtime, one lockfile.
5. **The size cost is bounded and honest.** ~150–250 MB
   (to measure in Step 16) on top of a 305 MB `dir` build.
   That is a lot — but it is a one-time download for a
   local-first tool, and it is visible in the package size
   rather than hidden in a first-run pip install that fails
   halfway through on a slow link.

**What would change this recommendation:** (a) the user
rejects the bundle size — then Option A is the fallback, with
the first-run network requirement and the host-Python variance
accepted explicitly; (b) `python-build-standalone` becomes
unmaintained or its builds fail hash verification — then the
interpreter source is re-evaluated (system Python + a
build-time venv is the fallback shape, which is Option A done
at build time rather than at first run); (c) a target platform
appears for which no `python-build-standalone` build exists —
then that platform gets Option A until a build exists.

### Decision 5 (2026-12-02) — Docker-first

**DECIDED by the user:** the Docker web container is the
FIRST execution environment for Step 16 — pinned Python
runtime + locked dependencies baked into `Dockerfile.web`,
no duplicate execution environments initially. This
reconciles with the Option B recommendation as follows:
Option B's mechanism (bundled interpreter + pre-built venv)
applies to the **Docker image first** (§5), and to the
**Electron package second** (interpreter as an
`extraResources` artifact + the OPEN-D22-1 bridge change,
deferred, not dropped). The Electron path is sequenced
after the Docker path; it is not an alternative runtime and
not a second worker implementation. The exact interpreter
pin stays OPEN-15-P2-2 — a Step 16 build-time choice for
the Docker image.

## 3. Details of the recommended shape

- **Interpreter pin:** one `python-build-standalone` release
  + one CPython version, pinned by release date and SHA-256
  (the same discipline as the dev.to packaging note checked
  2026-12-02: pin the release AND the hash in the build
  script). PROPOSED starting point: CPython 3.13.x (the
  version every Oct–Nov 2026 check in the Dependency Review
  used, and the version whose wheels exist for
  `cryptography`/`lxml`) from a 2026-11 release — the exact
  release is chosen at build time in Step 16, not here.
  CPython 3.14/3.15 are available in newer
  `python-build-standalone` releases, but the dependency
  tree was verified against 3.12/3.13-era wheels; moving to
  3.14+ needs a wheel-availability check first.
- **Flavour:** `install_only_stripped` (the smallest
  relocatable build; the flavour `uv` uses and the flavour
  cited in the provenance note checked 2026-12-02).
- **Venv location:** `<data-dir>/relay-venv/` (created at
  first run from the bundled interpreter) OR pre-built into
  the package under `resources/relay-venv/` (preferred — no
  first-run install). The decision between "pre-built in the
  package" and "built at first run from the bundled
  interpreter" is a Step 16 build detail: pre-built is
  better for offline-first; first-run-built is better for
  package size (the venv is built once per host, not shipped
  per download). Either way the interpreter is bundled and
  the packages are pinned.
- **Lockfile:** a `requirements.txt` with exact pins +
  `--hash` entries (or a `uv.lock` / `pip freeze` output
  recorded in the repo), verified at build time. The lockfile
  is reviewed the same way the Cargo lockfile is reviewed
  (Dependency & Licence Audit §6 rule 3: ship from a verified
  lockfile; review lockfile diffs on every update).
- **Updates:** the Relay runtime is updated by shipping a new
  app build with a new interpreter pin + new lockfile. There
  is no in-app `pip install --upgrade`, no auto-update of the
  venv, and no mechanism by which a running app can change
  its own libraries. (Auto-update as a whole is OPEN-D22-5
  and stays off by default.)
- **Health reporting:** `relay.health` reports the runtime
  state honestly: `bundled` (interpreter present, venv
  ready), `provisioning` (first-run venv build in progress),
  `relay-runtime-not-installed` (no interpreter — only
  possible if the bundle is damaged or the user is on an
  Option A fallback), `degraded` (venv present but a package
  import failed — with the package named, never silently
  working around it).
- **What the Electron main does NOT do:** it does not spawn
  Python, does not import packages, and does not manage the
  venv. The engine (Core) owns the worker child process
  (Relay Design §1.1); Electron main stays a transport for
  engine↔renderer traffic, as the Event Architecture doc
  requires.

## 4. Supply-chain controls (all options, mandatory)

- Hash-pinned everything: the interpreter (SHA-256 from the
  release's `SHA256SUMS`), every wheel (hash-pinned
  lockfile). A download whose hash does not match is refused,
  not retried with a different source.
- No `pip install <unpinned-name>` anywhere in the product,
  the build, or the docs. The lockfile is the only install
  source.
- Advisory check on the resolved tree before ship
  (Dependency Review §4).
- The venv is a data-dir artifact, not part of the app's code
  signing scope — but the interpreter binary IS part of the
  packaged app, so it is covered by whatever signing decision
  D-22 reaches (OPEN-D22-3: unsigned initially).

## 5. What the Docker web image would need

**Decision 5 (2026-12-02) makes this section the FIRST
application of Option B.** The Docker image gets the
bundled interpreter + pre-built venv in Step 16; the
Electron package gets the same mechanism second (deferred,
not dropped).

- The Docker web image (`Dockerfile.web` +
  `docker-compose.web.yml`, commit `8800c6d`) builds the
  frontend + a Node proxy + the Rust engine in one container.
  Adding the Relay means adding the same bundled interpreter
  + pre-built venv to that image: a build stage that downloads
  the pinned `python-build-standalone` release (SHA-256
  verified), creates the venv, installs the pinned lockfile,
  and copies the result into the final image. The venv lives
  in the image (read-only), NOT in the `molecule-data` named
  volume — the volume holds the data dir (DB + evidence dir,
  Evidence Design §4), and the runtime is part of the image,
  so a container rebuild updates the runtime cleanly.
- The engine inside the container spawns the worker exactly
  as on the desktop (stdio, HMAC per-launch key) — no new
  container, no new port, no new network surface. The
  container stays loopback-only (the existing posture).
- Image size grows by the same ~150–250 MB (to measure).
  That is a real cost for a Docker image, and it is the same
  cost as the Electron bundle — one runtime, two shapes.
- **Not verified:** no Docker build was run for this doc
  (Docker unavailable in the sandbox — the same standing
  note as Steps 2–14). The Dockerfile change is a Step 16
  task, verified on the host.

## 6. Open items from this document

- **P2** — The packaging decision itself. **DECIDED
  2026-12-02 (user decision 5): Docker-first** — Docker web
  container first, pinned Python runtime + locked
  dependencies, no duplicate execution environments
  initially; Option B's mechanism (bundled interpreter +
  pre-built venv) applies to the Docker image first,
  Electron package second (deferred, not dropped). Exact
  interpreter pin remains OPEN-15-P2-2 (Step 16 build-time
  choice for the Docker image).
- **OPEN-15-P2-1** — Pre-built venv in the package vs.
  built at first run from the bundled interpreter (§3).
- **OPEN-15-P2-2** — Exact interpreter pin (CPython version
  + `python-build-standalone` release) — chosen at build
  time in Step 16.
- **OPEN-15-P2-3** — Measured size of the Relay runtime
  (PROPOSED estimate 150–250 MB) — measure in Step 16.
- **OPEN-15-P2-4** — Whether the `dir` target's size growth
  changes the AppImage/rpm calculus in D-22 (an AppImage
  carrying a Python runtime is bigger but still one file —
  confirm the AppImage still builds and launches on the
  Fedora host in Step 16).
