# Molecule — Packaging Evaluation (Step 13, D-22)

**Date:** 2026-12-01 · **Status:** evaluation complete, recommendation explicit.
**Decision it serves:** D-22 (open-decisions doc) — "No tool picked now — a
Step 13 packaging evaluation is commissioned (electron-builder as leading
candidate vs alternatives; signing/notarisation per OS). A pick is required
before any release."

**This is an evaluation, not a release.** No release was cut, no installer
was published, no package was signed, and no packaging dependency was added
to `package.json` (see §5). The recommendation below is the pick D-22 asks
for; adopting it (adding the dependency + the bridge change in §4) is a
separate, user-approved step before any release.

## 1. Recommendation

**Adopt electron-builder (v26) for Molecule packaging, Linux-first.**

- Primary targets: `dir` (unpacked, for testing) and `AppImage` (single-file,
  portable, no install step — the best fit for a local-first tool handed to
  one user on one Fedora host), with `rpm` as the secondary installed
  target for the user's Fedora 42 host.
- Defer: `deb` (only if a Debian/Ubuntu user appears), macOS/Windows
  targets and signing/notarisation (no macOS/Windows host exists in this
  project; signing per OS is a separate decision when a target OS is
  chosen — see §6).
- Required follow-up work before any release (§4): one bridge change
  (engine lookup in `process.resourcesPath`) and one config refinement
  (stop duplicating the engine binary inside `app.asar`). Both are small
  and both are recorded here, not silently done.

## 2. Constraints the pick was judged against

| # | Constraint (from the brief / repo) | Why it matters |
|---|------------------------------------|----------------|
| C1 | Electron ^37 + React 18 + Vite 6, `dist/` output, `main: dist/main/main.js` | The packager must consume the existing build without restructuring it |
| C2 | Rust sidecar binary `dist/engine/molecule-engine` (~17 MB, must stay a real executable file with +x) | It cannot live inside `app.asar` (asar is not executable); it needs `extraResources` or `asarUnpack` |
| C3 | Single-file SQLite (`molecule.db`) + `dek.key` in the data dir, created at first run | Nothing to bundle except the app; the data dir must NOT be packaged or wiped by an update |
| C4 | OS credential store (libsecret/dbus on Linux) with a 0600-file fallback | No packaging impact, but the packaged app must run with a normal user session/dbus for the store to work |
| C5 | Offline-first, local-only | No installer-time downloads; auto-update, if ever enabled, must be self-hosted/optional, never mandatory |
| C6 | Linux-first, user's Fedora 42 host in mind | `rpm`/`AppImage`/`dir` matter; `deb` does not yet; signing is per-OS and currently unsigned |
| C7 | No new mandatory infrastructure; no silent new dependencies | The packager is a devDependency added only on approval; the trial used `--no-save` |

## 3. Candidates

### 3.1 electron-builder 26.18.0 — RECOMMENDED (trialled)

**Trial evidence (2026-12-01, this sandbox, network available):**

- Installed with `npm install --no-save electron-builder@26` — 244
  packages in 22 s, no errors (deprecation warnings only: rimraf 2,
  glob 7, inflight — old transitive deps, see §6).
- Trial config (`/tmp/eb-trial/electron-builder.yml`, not committed):
  `appId: dev.molecule.app`, `files: [dist/**, package.json]`,
  `extraResources: [{from: dist/engine/molecule-engine, to: engine/molecule-engine}]`,
  `linux: {target: dir}`.
- `npx electron-builder --linux dir` — **exit 0 in ~11 s**. It ran
  `@electron/rebuild`, downloaded Electron 37.10.3, and produced
  `/tmp/eb-trial/out/linux-unpacked` (**305 MB** total).
- Output verified:
  - `resources/engine/molecule-engine` — real ELF x86-64 executable,
    mode `rwxrwxr-x`, 17 MB; answers `app.ping` over stdio standalone
    (`{"ok":true, ...}`).
  - `resources/app.asar` — 5.8 MB (renderer + main).
  - Packaged app launched under `xvfb-run` with
    `--remote-debugging-port=9224 --no-sandbox`: CDP page target
    appeared in ~1 s, title "Molecule — Secure Network Orchestration",
    renderer loaded from `app.asar`, login page rendered.
  - The packaged app did **not** start its engine (no engine process;
    `app.getStatus` returned the bridge's honest down-state fallback,
    `backendAvailable: false`, synthetic `local-<8hex>` instance id).
    Cause: §4 — the bridge has no `process.resourcesPath` candidate.
    This is a packaging-wiring gap, not a builder failure: the binary
    is present, executable, and correct.
- The Rust binary's runtime deps are minimal (`libgcc_s`, `libm`,
  `libc`); the Electron binary's highest referenced glibc symbol in
  the trial is `GLIBC_2.25`. The trial host runs glibc 2.39; Fedora
  42 ships glibc 2.41 — comfortably above both. No Fedora-specific
  blocker was found (not run on Fedora itself — see §6).

**Fit against the constraints:** C1 ✓ (consumes `dist/` as built);
C2 ✓ (`extraResources`, verified +x); C3 ✓ (data dir untouched by
the package); C4 ✓ (no change); C5 ✓ (dir/AppImage need no network;
`electron-updater` is optional and was not enabled); C6 ✓
(dir/AppImage/rpm from one config); C7 ✓ (trial was `--no-save`;
the repo tree is unchanged).

**Costs:** the largest dependency footprint of the three (244
packages, several deprecated transitives); build-time network is
required (Electron download from GitHub releases — worked in this
sandbox, untested on the Fedora host); `author`/`description`
metadata warnings until `package.json` gains them; `chrome-sandbox`
needs setuid or `--no-sandbox` for the `dir` target (installer
targets handle this).

### 3.2 Electron Forge (v7) — viable, not recommended

- Uses `electron-packager` under the hood with makers (`@electron-forge/maker-*`).
  It can carry the sidecar via `packagerConfig.extraResource` and has a
  Vite plugin (`@electron-forge/plugin-vite`), but adopting it would
  mean reworking the existing Vite/dev scripts (`scripts/dev.mjs`,
  `dev:electron`, `dev:renderer`) around Forge's dev server — churn
  for no gain over builder.
- Linux makers (deb/rpm/AppImage via `maker-deb`/`maker-rpm`/
  `maker-appimage` — the last via `app-builder-lib`, i.e. builder's
  own library) are thinner than builder's native targets, and
  auto-update on Linux is weaker (Forge leans on Squirrel, which has
  no first-class Linux story; builder's `electron-updater` with a
  generic provider fits the offline/self-hosted constraint better).
- **No trial build was run for Forge** — judged on documented
  capability against C1–C7, where it loses to builder on C2/C5/C6
  maturity and on adoption cost. A trial would not change the ranking.

### 3.3 electron-packager — not recommended

- Does the bare minimum (copies Electron + app into a dir). It can
  carry the sidecar (`--extra-resource`), and it is the smallest
  dependency, but it provides **no installers, no AppImage/rpm, no
  auto-update, no signing** — every one of those would need a second
  tool. That is two tools to learn, configure, and keep working
  instead of one, for a project that needs at most one Linux target
  family. It remains a fallback if builder ever becomes unmaintained.
- **No trial build was run** — packager's documented behaviour is
  sufficient to rank it last on C5/C6 completeness.

## 4. Required follow-up before any release (not done in Step 13)

1. **Bridge engine lookup (small, required).** `src/main/bridge.ts`
   `resolveEnginePath()` must try
   `path.join(process.resourcesPath, "engine", "molecule-engine")`
   FIRST in production, before the asar-internal candidates. Today
   the asar-internal path "exists" (Electron's `fs` sees into asar)
   but cannot be executed, so a packaged app starts with the engine
   down. Verified in the trial: binary present and working, app
   reporting down. After the change, re-run the trial and confirm
   the packaged app signs in against its own engine.
2. **Config refinement.** Exclude the engine from `files`
   (`!dist/engine/**`) so it is not duplicated inside `app.asar`
   (17 MB wasted in the trial output). `extraResources` alone
   carries it.
3. **Adopt the dependency on approval.** `npm install --save-dev
   electron-builder@26` + commit `electron-builder.yml` (or the
   `build` key in `package.json`) + an `appId` (the trial used the
   placeholder `dev.molecule.app`; the real id is a release
   decision) + `author`/`description` in `package.json`.
4. **Release targets.** Trial `AppImage` and `rpm` on the real
   Fedora 42 host (not done — no host access in this sandbox), then
   decide signing (unsigned initially is acceptable for a
   local-first, single-user tool; record the decision explicitly).

## 5. What the trial did and did not change

- `npm install --no-save electron-builder@26` added 244 packages to
  `node_modules` only. They were removed afterwards with
  `npm prune`; `package-lock.json` was restored (`git checkout`),
  and `npm run build` was re-run cleanly. `git status` is clean of
  packaging changes.
- Trial artefacts live only in `/tmp/eb-trial/` (305 MB unpacked
  dir) and `/tmp/eb-engine-test/` — ephemeral, not shipped.
- No release, installer, signature, or publish step was run.
  No account, host, or network configuration was touched.

## 6. Open items and risks

- **OPEN-D22-1 (release wiring):** §4 items 1–4 are required before
  any release. The bridge change is the only code change; the rest
  is config + a host trial.
- **OPEN-D22-2 (Fedora trial not run):** the `dir` target was
  verified in this sandbox (Ubuntu, glibc 2.39) only. `AppImage`
  and `rpm` must be trial-built and launched on the real Fedora 42
  host before either is claimed working. Docker is not available in
  this sandbox, so no containerised build was attempted.
- **OPEN-D22-3 (signing):** unsigned initially. If the app is ever
  distributed beyond the single host, decide signing/notarisation
  per OS at that point (D-22's original scope).
- **OPEN-D22-4 (builder dependency weight):** 244 packages with
  deprecated transitives (rimraf 2, glob 7, inflight). Acceptable
  for a dev-only tool, but pin the major version and re-evaluate if
  builder's maintenance lapses (electron-packager is the fallback).
- **OPEN-D22-5 (auto-update):** not enabled, not evaluated beyond
  noting `electron-updater` supports a generic (self-hosted)
  provider, which is the only shape compatible with C5. Enabling
  it is a separate decision; the default must stay "no automatic
  update" for a local-first tool.
