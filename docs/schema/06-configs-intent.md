# Molecule — Config Files and Intent Objects

Scope: config files and intent objects for GitHub issue #14 (schema documentation).
Repo: `~/workspace/molecule`, HEAD `3675af7`.

**Read-only rule observed:** nothing under `~/workspace/molecule` was modified.
All file contents below are from the committed tree (`git show HEAD:<path>` /
`git grep` at HEAD), unless a divergence is explicitly flagged.

**Working-tree divergence — resolved at this HEAD.** The first draft
noted uncommitted changes in `docs/itsm/MOLECULE_ITSM_STEP15_RELAY_DESIGN.md`
(§4.4 per-target result `facts` field), `relay/molecule_relay/capabilities.py`,
`relay/tests/test_capabilities.py`, `rust/src/relay.rs`,
`rust/tests/fake_relay_worker.py`, `rust/tests/relay_step16_tests.rs`
(the #13 facts fix: three-layer facts object, top-level `facts`,
`details.facts` fallback in the engine). Those changes are now
committed (`da99717`, issue #13) and the tree is clean at HEAD
`3675af7`; §B.5 below documents the committed shape.

**Counts:** 22 config / config-doc files inventoried (§A.1–A.14, incl. the two
config docs), plus 20 script/harness files (§A.15) — 42 files total.
**28 distinct environment variables** (§A.16). **4 intent definitions found**
(§B.1–B.4); 9 further items checked and found **not** to be intents (§B.6).

---

## A. Config files

### A.0 What counts as a config file here — and what does not exist

Inventory method: `find` for `*.yml / *.yaml / *.json / *.toml / *.ini / *.cfg /
*.conf / Dockerfile* / .env* / *.mjs` excluding `.git`, `node_modules`,
`rust/target`, `dist`; plus `git ls-files` cross-check. No `.yaml`, `.ini`,
`.cfg`, or `.conf` files exist anywhere in the tree. No CI config exists
(no `.github/` directory, no workflow files — confirmed by
`docs/itsm/MOLECULE_CONTINUITY_AND_REPOSITORY_AUDIT.md` §9.5 and by listing).

**No `.env` files exist.** No `.env`, `.env.example`, `.env.local`, or any
`.env*` file is tracked or present in the working tree. Environment is
supplied by the shell / compose `environment:` blocks / Docker `ENV`
instructions only. There is no dotenv loader anywhere in the code
(no `dotenv` dependency in `package.json`, `rust/Cargo.toml`, or
`relay/requirements-relay.txt`).

**No electron-builder config exists.** There is no `electron-builder` key in
`package.json`, no `electron-builder.yml/.json/.js`, no `electron-builder`
dependency in `package.json` or `package-lock.json`, and no
electron-forge/packager config. Packaging is an open decision: Step 13
evaluation recommends electron-builder v26, Linux-first (`dir` + `AppImage`)
— see `docs/itsm/MOLECULE_ITSM_PACKAGING_EVALUATION.md` — but the user has
not yet approved it before any release, and `dist/` is a raw build, not an
installer. (Sources: `docs/itsm/MOLECULE_CONTINUITY_AND_REPOSITORY_AUDIT.md`
§9.5/§10, `docs/itsm/MOLECULE_ITSM_OPEN_DECISIONS.md` D-22, `DOCKER_CHECK.md`
§"Known limits".)

**No `relay/pyproject.toml` or `relay/setup.py` exists.** Relay packaging is
`relay/requirements-relay.txt` (direct pins) + `relay/requirements-relay.lock`
(hash-pinned) only — see §A.13. There is no `setup.cfg`, `MANIFEST.in`, or
`pyproject.toml` under `relay/`.

### A.1 `docker-compose.yml` — MVP Docker check (no ports, no volumes)

Purpose: one command (`docker compose up --build`) proves the MVP builds and
starts. It builds the check image and runs `scripts/docker-check.sh`
(engine smoke test + headless Electron under Xvfb); exits 0 when both pass.
Fresh throwaway state on every run; nothing is persisted and **no port is
published**. The GUI itself is used natively, not from this container.

| Key | Value | Meaning |
|---|---|---|
| `services.molecule-check.build.context` | `.` | Build context is the repo root. |
| `services.molecule-check.build.dockerfile` | `Dockerfile` | Check image (§A.10). |
| `services.molecule-check.image` | `molecule-mvp:2026-12-01` | Image tag (date-stamped). |
| `services.molecule-check.init` | `true` | PID 1 init (reaps zombies). |
| `services.molecule-check.environment.ELECTRON_DISABLE_SANDBOX` | `"1"` | Electron runs without its sandbox (required as root in a container). |
| `services.molecule-check.command` | `["bash", "scripts/docker-check.sh"]` | The check entrypoint (§A.15). |

Networks/volumes: none declared. No environment variables consumed from the
host (the one variable is set inline).

### A.2 `docker-compose.web.yml` — Docker web serving (browser access)

Purpose: serve the whole app in a browser — `docker compose -f
docker-compose.web.yml up --build`, then open `http://localhost:8080`.
One container serves the built frontend over HTTP and proxies JSON-RPC to the
real Rust engine (`scripts/web-server.mjs`). The Electron app is untouched;
this is an additional browser path, not a replacement.

| Key | Value | Meaning |
|---|---|---|
| `services.molecule-web.build.context` | `.` | Repo root. |
| `services.molecule-web.build.dockerfile` | `Dockerfile.web` | Web image (§A.11). |
| `services.molecule-web.image` | `molecule-web:2026-12-01` | Image tag (date-stamped). |
| `services.molecule-web.init` | `true` | PID 1 init. |
| `services.molecule-web.ports` | `"127.0.0.1:8080:8080"` | **Loopback-only by design (D-18):** mapped to `127.0.0.1` on the host, never `0.0.0.0`. The server binds `0.0.0.0` inside the container only so Docker port mapping works. |
| `services.molecule-web.volumes` | `molecule-data:/app/data` | Named volume; data persists so the first-admin account survives container restarts. Reset with `docker compose -f docker-compose.web.yml down -v`. |
| `services.molecule-web.environment.MOLECULE_DATA_DIR` | `"/app/data"` | Engine data dir inside the container (DB + evidence). |
| `services.molecule-web.environment.MOLECULE_WEB_PORT` | `"8080"` | Port the Node web server listens on (inside the container). |
| `volumes.molecule-data` | (named volume, no options) | Docker-managed named volume. |

Networks: none declared (default bridge). No host environment variables are
consumed; both variables are set inline.

### A.3 `deploy/elasticsearch/docker-compose.yml` — Elasticsearch Model B

Purpose: one-command local setup for the Step 11 Model B search provider:
a single-node Elasticsearch on the same host as Molecule, loopback-only,
dedicated volume, explicit enable. **Never default-on:** starting this
container does NOT enable search in Molecule; an admin must still explicitly
configure the provider in the app (Search Index page, or
`search.elasticsearch.configure`) with this base URL and an API-key secret.
Molecule works fully on SQLite FTS5 with the container stopped.

| Key | Value | Meaning |
|---|---|---|
| `services.elasticsearch.image` | `docker.elastic.co/elasticsearch/elasticsearch:9.5.7` | **Pinned image.** Elasticsearch 9.5.7 (released 2026-11-23, current at Step 11 research, 2026-12-01). Default distribution licensed under Elastic License 2.0 (NOT an OSI licence). See `docs/itsm/MOLECULE_ELASTICSEARCH_LICENCE_ANALYSIS.md`; bundling gate OPEN-11-1: Model B does NOT ship until the user signs off on the licence. |
| `services.elasticsearch.container_name` | `molecule-elasticsearch` | Fixed container name. |
| `services.elasticsearch.restart` | `"no"` | Never auto-restart. |
| `services.elasticsearch.environment` | `discovery.type=single-node` | Single-node cluster (no discovery). |
| | `xpack.security.enabled=true` | Security (auth) on. |
| | `xpack.security.http.ssl.enabled=true` | HTTPS on the HTTP API. |
| | `xpack.security.transport.ssl.enabled=true` | TLS on inter-node transport. |
| | `xpack.security.enrollment.enabled=false` | No enrolment tokens. |
| | `ELASTIC_PASSWORD` | Set from the host environment (see §A.16; the file's own header says: change before first start, keep out of git, no generated password file is committed). |
| | `ES_JAVA_OPTS=-Xms2g -Xmx2g` | 2 GiB JVM heap (min = max). |
| | `cluster.name=molecule-itsm` | Cluster name. |
| | `node.name=molecule-es-01` | Node name. |
| `services.elasticsearch.ports` | `"127.0.0.1:9200:9200"` | Loopback-only; not reachable from the LAN. |
| `services.elasticsearch.volumes` | `molecule-elasticsearch-data:/usr/share/elasticsearch/data` | Dedicated data volume. |
| `services.elasticsearch.mem_limit` | `4g` | 4 GiB container limit (S-18 provisional budget: 4 GiB container, 2 GiB heap; ceilings RESOLVED–CONDITIONAL on cold-start/RSS/index-size measurements, which are UNMEASURED in the sandbox — measure on the host before publishing any figure as fact). |
| `services.elasticsearch.healthcheck.test` | `curl -sk -u elastic:${ELASTIC_PASSWORD:-<default>} https://127.0.0.1:9200/_cluster/health \|\| exit 1` | Cluster-health probe over HTTPS with basic auth; falls back to a local-only default password when `ELASTIC_PASSWORD` is unset (the default value itself is a local-only placeholder — see §A.16 note on redaction). |
| `services.elasticsearch.healthcheck.interval` / `timeout` / `retries` / `start_period` | `10s` / `5s` / `12` / `60s` | Probe every 10 s, 5 s timeout, 12 retries, 60 s grace after start. |
| `volumes.molecule-elasticsearch-data.name` | `molecule-elasticsearch-data` | Explicitly named volume. |

Networks: none declared. Host env consumed: `ELASTIC_PASSWORD` only.
Usage (host only — Docker is not available in the sandbox, so this was never
run here): `cd deploy/elasticsearch && docker compose up -d`, then
`curl -k -u elastic:<password> https://127.0.0.1:9200/`.

### A.4 `deploy/elasticsearch/docker-compose.opensearch.yml` — OpenSearch alternative

Purpose: the licence-clean alternative to §A.3 — OpenSearch 3.10.1 (released
2026-11-24), Apache License 2.0 throughout. **Evaluated, NOT the pinned
default**; see `docs/itsm/MOLECULE_OPENSEARCH_EVALUATION.md` and OPEN-11-1
(the user still has to sign off on which distribution Model B ships with).
Same rules as §A.3: single node, loopback-only, dedicated volume, 4 GiB
budget, never default-on. Compatibility note: the Molecule ES provider speaks
only the index/search/mappings/health subset of the REST API, which
OpenSearch 3.x implements compatibly for the calls Molecule makes (index,
bulk, search, mappings, cluster health, delete-by-query). NOT verified
against a live OpenSearch node in the sandbox (no Docker here) — live
verification is a host step.

| Key | Value | Meaning |
|---|---|---|
| `services.opensearch.image` | `opensearchproject/opensearch:3.10.1` | Pinned image. |
| `services.opensearch.container_name` | `molecule-opensearch` | Fixed container name. |
| `services.opensearch.restart` | `"no"` | Never auto-restart. |
| `services.opensearch.environment` | `cluster.name=molecule-itsm` | Cluster name (same as ES). |
| | `node.name=molecule-os-01` | Node name. |
| | `discovery.type=single-node` | Single-node cluster. |
| | `bootstrap.memory_lock=true` | Lock JVM heap in memory (no swapping). |
| | `OPENSEARCH_JAVA_OPTS=-Xms2g -Xmx2g` | 2 GiB JVM heap. |
| | `OPENSEARCH_INITIAL_ADMIN_PASSWORD` | Admin password, from the host environment (see §A.16). |
| `services.opensearch.ports` | `"127.0.0.1:9200:9200"` | Loopback-only, same port as ES (the two compose files are alternatives, not run together). |
| `services.opensearch.volumes` | `molecule-opensearch-data:/usr/share/opensearch/data` | Dedicated data volume. |
| `services.opensearch.mem_limit` | `4g` | 4 GiB container limit. |
| `services.opensearch.healthcheck.test` | `curl -sk -u admin:${OPENSEARCH_INITIAL_ADMIN_PASSWORD:-<default>} https://127.0.0.1:9200/_cluster/health \|\| exit 1` | Cluster-health probe as `admin`, with a local-only default when the variable is unset. |
| `services.opensearch.healthcheck.interval` / `timeout` / `retries` / `start_period` | `10s` / `5s` / `12` / `60s` | Same as §A.3. |
| `volumes.molecule-opensearch-data.name` | `molecule-opensearch-data` | Explicitly named volume. |

Networks: none declared. Host env consumed: `OPENSEARCH_INITIAL_ADMIN_PASSWORD` only.

### A.4a Config docs: `deploy/elasticsearch/README.md` and `DOCKER_CHECK.md`

**`deploy/elasticsearch/README.md`** — the operator doc for §A.3–A.4.
Pinned-versions table: `docker-compose.yml` → Elasticsearch **9.5.7**
(Elastic License 2.0, not OSI); `docker-compose.opensearch.yml` →
OpenSearch **3.10.1** (Apache 2.0). Start (host only): `cd
deploy/elasticsearch`, set the password variable from the host environment,
`docker compose up -d` (ES) or `docker compose -f
docker-compose.opensearch.yml up -d` (OpenSearch); check with `curl -k -u
elastic:<password> https://127.0.0.1:9200/` and `/_cluster/health`. Wiring
Molecule to it (explicit enable): (1) create an API key on the cluster
(`POST /_security/api_key`, only `create_index`, `index`, `delete`, `read`
on the `molecule_itsm_v1` index); (2) store the API-key value as a secret
(`aaa.secrets.create`, kind `api-key` — encrypted in the engine secret
store; only the secret id is recorded in the ES config); (3) as Admin,
configure the provider (Search Index page, or
`search.elasticsearch.configure`): `model: b` (local) — or `a` for an
operator-managed external cluster (any http(s) URL; Model B loopback rules
do not apply); `baseUrl: https://127.0.0.1:9200` (Model B; TLS on by default
in ES 8+/9.x — plain `http://` to a non-loopback host is refused, and a
Model B URL must be loopback); `apiKeySecretId` (the secret id from step 2);
`indexName: molecule_itsm_v1` (default); (4) probe
(`search.elasticsearch.probe`) — the status page must show `available` and
the cluster version before any record is indexed. Bundling gate OPEN-11-1
(standing): Model B cannot ship until the user signs off on the licence;
the compose files are the deliverable, not a shipped/approved deployment.

**`DOCKER_CHECK.md`** — "Molecule — how to check this zip". Config-relevant
content: the Docker Compose check (§A.1), the Docker web path (§A.2, incl.
the Step 16 Relay runtime in `Dockerfile.web` — interpreter pin
OPEN-15-P2-2, LGPL-2.1 paramiko and scp checklists, Relay UI notes, and
"what is NOT verified — host check required"), native GUI run instructions,
what was verified before the zip was made, and known limits of the snapshot
(incl. electron-builder v26, Linux-first, recommended but not adopted yet;
see §A.0). It is a procedure/verification doc, not a config file itself, and
its claims are not re-verified here.

### A.5 `package.json` — Node/Electron app manifest

Purpose: the Electron app's manifest (name `molecule`, version `0.2.0`,
`private: true`). Description: "Molecule — lightweight, local-first,
Electron-based network orchestrator. Phase C: Electron integration with the
real Rust AAA engine (first-admin, login + MFA, all 24 AAA screens wired to
the engine)."

| Key | Value | Meaning |
|---|---|---|
| `main` | `dist/main/main.js` | Electron main-process entry (compiled output). |
| `engines.node` | `>=20` | Minimum Node version. |
| `dependencies.react` / `react-dom` | `^18.3.1` | Only runtime dependencies. |
| `devDependencies` | `@types/node ^22.10.0`, `@types/react ^18.3.12`, `@types/react-dom ^18.3.1`, `@vitejs/plugin-react ^4.3.4`, `electron ^37.0.0`, `typescript ^5.7.2`, `vite ^6.0.3` | Build/dev toolchain. No electron-builder/forge/packager dependency (see §A.0). |
| `scripts.build` | `tsc -p tsconfig.node.json && tsc --noEmit -p tsconfig.json && vite build && node scripts/copy-engine.mjs` | Full build: compile main, typecheck renderer, Vite build, copy engine binary into `dist/engine/`. |
| `scripts.dev` | `node scripts/dev.mjs` | Dev runner (§A.15). |
| `scripts.dev:electron` | `VITE_DEV_SERVER_URL=http://localhost:5173 electron .` | Electron against the Vite dev server. |
| `scripts.dev:renderer` | `vite --port 5173 --strictPort` | Vite dev server only, fixed port 5173. |
| `scripts.preview` | `vite preview --port 4173` | Preview the production build on port 4173. |
| `scripts.start` | `electron .` | Run the built app. |
| `scripts.typecheck` | `tsc --noEmit -p tsconfig.json && tsc --noEmit -p tsconfig.node.json` | Typecheck both configs. |
| `scripts.copy-engine` | `node scripts/copy-engine.mjs` | Copy the Rust engine binary into the build (§A.15). |

No `build` (electron-builder) key, no `config` key, no other fields.

### A.6 `package-lock.json` — locked Node dependency tree

Purpose: lockfile for `package.json` (npm, lockfile version not restated
here — read the file's `lockfileVersion` field for the exact value). Pins
every transitive dependency of the §A.5 tree. Not hand-edited; regenerated
by npm. No settings of its own beyond the resolved tree.

### A.7 `vite.config.ts` — Vite renderer build/dev config

```ts
import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";
export default defineConfig({
  plugins: [react()],
  base: "./",
  build: { outDir: "dist/renderer", emptyOutDir: true },
  server: { port: 5173, strictPort: true },
});
```

| Key | Value | Meaning |
|---|---|---|
| `plugins` | `[react()]` | React fast-refresh / JSX plugin. |
| `base` | `"./"` | Relative asset base, so the built renderer loads from `file://` (Electron) as well as HTTP. |
| `build.outDir` | `"dist/renderer"` | Renderer output directory. |
| `build.emptyOutDir` | `true` | Wipe the output dir before each build. |
| `server.port` | `5173` | Vite dev server port. |
| `server.strictPort` | `true` | Fail instead of picking another port if 5173 is taken. |

No environment variables are read here. Note the CSP in `index.html` (§A.9)
allows `connect-src http://localhost:5173 ws://localhost:5173` for this dev
server.

### A.8 `tsconfig.json` — renderer + shared TypeScript config

Single-line JSON in the file; expanded here:

| Key | Value | Meaning |
|---|---|---|
| `compilerOptions.target` | `ES2022` | Output language level. |
| `compilerOptions.lib` | `["ES2022", "DOM", "DOM.Iterable"]` | Library files (browser DOM available). |
| `compilerOptions.module` | `ESNext` | Module system (bundler-resolved). |
| `compilerOptions.moduleResolution` | `bundler` | Vite-style resolution. |
| `compilerOptions.jsx` | `react-jsx` | Automatic JSX runtime (no `import React` needed). |
| `compilerOptions.strict` | `true` | Strict type checking. |
| `compilerOptions.noUnusedLocals` / `noUnusedParameters` | `true` | Unused locals/params are errors. |
| `compilerOptions.noFallthroughCasesInSwitch` | `true` | Switch fallthrough is an error. |
| `compilerOptions.forceConsistentCasingInFileNames` | `true` | Case-sensitive file-name checks. |
| `compilerOptions.skipLibCheck` | `true` | Skip type checking of declaration files. |
| `compilerOptions.types` | `["vite/client"]` | Vite client types (e.g. `import.meta.env` typings). |
| `include` | `["src/renderer", "src/shared", "vite.config.ts"]` | Renderer, shared IPC types, and the Vite config itself. |

### A.9 `tsconfig.node.json` — main/preload TypeScript config

| Key | Value | Meaning |
|---|---|---|
| `compilerOptions.target` | `ES2022` | Output language level. |
| `compilerOptions.lib` | `["ES2022"]` | No DOM (Node main process). |
| `compilerOptions.module` | `CommonJS` | CommonJS output (Electron main is CJS). |
| `compilerOptions.moduleResolution` | `node` | Node resolution. |
| `compilerOptions.esModuleInterop` | `true` | Default-import interop for CJS modules. |
| `compilerOptions.strict` / `noUnusedLocals` / `noUnusedParameters` / `forceConsistentCasingInFileNames` / `skipLibCheck` | `true` | Same strictness as §A.8. |
| `compilerOptions.outDir` | `dist` | Compiled main/preload output root. |
| `compilerOptions.rootDir` | `src` | Source root preserved under `dist/`. |
| `include` | `["src/main", "src/preload", "src/shared"]` | Main process, preload, shared IPC types. |

### A.10 `index.html` — renderer entry (config-adjacent)

Not a build config file, but it carries the app's Content Security Policy,
which is a security configuration:

| Item | Value |
|---|---|
| `lang` / `data-theme` | `en` / `system` |
| CSP `default-src` | `'self'` |
| CSP `script-src` | `'self'` |
| CSP `style-src` | `'self' 'unsafe-inline'` |
| CSP `img-src` | `'self' data:` |
| CSP `font-src` | `'self'` |
| CSP `connect-src` | `'self' http://localhost:5173 ws://localhost:5173` (Vite dev server) |
| Entry script | `/src/renderer/main.tsx` (module script, mounts `#root`) |
| Title | `Molecule — Secure Network Orchestration` |

### A.11 `Dockerfile` — MVP Docker check image

Purpose: build the Electron app + Rust AAA engine from source and run the
headless verification. This image does NOT serve a GUI (Electron cannot show
a window from a container without X forwarding); run the app natively for
the GUI (see `DOCKER_CHECK.md`).

| Stage / instruction | Value | Meaning |
|---|---|---|
| Base image | `node:24-bookworm` | Node 24 on Debian Bookworm. |
| `apt-get install` | `ca-certificates curl git build-essential pkg-config libssl-dev libsecret-1-dev libdbus-1-dev`, Electron runtime libs (`libnss3 libatk* libatspi2.0-0 libcups2 libdrm2 libxkbcommon0 libxcomposite1 libxdamage1 libxfixes3 libxrandr2 libgbm1 libasound2 libpango-1.0-0 libcairo2 libgtk-3-0 libnotify4 libxss1 libxtst6 xdg-utils libxcb1 libxcursor1 libxi6 libxinerama1 libxrender1 libxext6`), `xvfb xauth` | Rust toolchain deps, Electron runtime deps, Xvfb for the headless Electron start. Apt lists removed after install. |
| Rust install | `curl https://sh.rustup.rs \| sh -s -- -y --default-toolchain stable --profile minimal` | Stable Rust via rustup, minimal profile. |
| `ENV PATH` | `"/root/.cargo/bin:${PATH}"` | Cargo binaries on PATH. |
| `WORKDIR` | `/app` | App root in the image. |
| `COPY` (deps layer) | `package.json package-lock.json` then `npm ci --no-audit --no-fund` | Cached dependency layer. |
| `COPY` (source) | `rust/ src/ scripts/ index.html vite.config.ts tsconfig.json tsconfig.node.json python-sdk/ docs/ README.md DOCKER_CHECK.md` | Application source (see `.dockerignore`, §A.14, for exclusions). |
| Build | `cargo build --release --manifest-path rust/Cargo.toml && npm run build` | Build the Rust engine, then the Electron app (`copy-engine` embeds the engine binary into `dist/engine/`). |
| `ENV MOLECULE_DATA_DIR` | `/tmp/molecule-data` | Fresh throwaway data dir per check run; nothing persists. |
| `ENV ELECTRON_DISABLE_SANDBOX` | `1` | Electron without sandbox (container). |
| `CMD` | `["bash", "scripts/docker-check.sh"]` | The check entrypoint. |

No ports exposed, no volumes, no other environment variables.

### A.12 `Dockerfile.web` — web-serving image (incl. Step 16 Relay runtime)

Purpose: build the Electron app + Rust engine from source (same build as
§A.11) and serve the built renderer over HTTP on `:8080`, proxying JSON-RPC
to the real engine. Adds the Step 16 local Relay runtime to the same
container: one container, no new port, loopback-only. Data persists in the
`molecule-data` volume (see §A.2); without it, first-admin setup would
repeat on every container start.

**Stage 1 — `relay-runtime` (base `node:24-bookworm`):**

| Item | Value | Meaning |
|---|---|---|
| `apt-get install` | `ca-certificates curl` only | Minimal: only what the interpreter download needs. |
| `ARG PBS_RELEASE` | `20261110` | python-build-standalone release. |
| `ARG PBS_CPYTHON` | `3.13.18` | CPython version. |
| `ARG PBS_SHA256` | `f2d2199eb25880e07863b391cf7124e7ffa1338b0d65600dfcec117c4223a7fb` | SHA-256 of the interpreter asset. Bump all three ARGs together, never one alone. |
| Interpreter asset | `cpython-3.13.18+20261110-x86_64-unknown-linux-gnu-install_only_stripped.tar.gz`, 35,596,130 bytes | From `https://github.com/astral-sh/python-build-standalone/releases/download/${PBS_RELEASE}/…`. Hash re-verified at build time; a mismatch refuses the build. Why 3.13.x from a 2026-11 release: Packaging doc §3 — the version every Oct–Nov 2026 check in the Dependency Review used, and the version whose wheels exist for `cryptography`/`lxml`. CPython 3.14/3.15 exist in newer releases, but the dependency tree was verified against 3.12/3.13-era wheels. |
| Interpreter layout | Extracted to `/app/relay-python`; venv created at `/app/relay-venv` from it | Both directories are copied into the final image at the SAME absolute paths, so the venv's `pyvenv.cfg` `home` pointer stays valid. Do not move either directory without rebuilding the venv. |
| Lockfile install | `COPY relay/requirements-relay.lock` then `pip install --no-cache-dir --disable-pip-version-check --require-hashes -r /tmp/requirements-relay.lock` | The hash-pinned lockfile is the only install source (exact pins + SHA-256 per file). `relay/requirements-relay.txt` is the direct-pin source the lockfile was generated from; it is NOT installed directly. No `pip install <name>`. The build REQUIRES `relay/` in the build context. |
| Post-install asserts | `import paramiko` prints version; `import nornir_netmiko` prints installed | Smoke-checks that the pinned packages import. |
| LGPL-2.1 (paramiko + scp) | Licence texts copied from each installed wheel's `dist-info` into `/app/licenses/paramiko-LICENSE` and `/app/licenses/scp-LICENSE`, asserted present and naming the LGPL (`grep -qi "GNU LESSER GENERAL PUBLIC LICENSE"`); a missing licence file fails the build | L1 of the Dependency Review §2.6 checklist (scp is LGPL-2.1-or-later, second copyleft-family licence in the tree, §4.2 — same checklist applies in kind). L2 source availability: paramiko==5.1.0 sdist recorded in `DOCKER_CHECK.md` (PyPI sdist URL + SHA-256); built FROM the released wheel, not a private fork. L3 replaceability: imported as an ordinary library from site-packages, not statically linked or vendored. L4 no further restrictions. L5 ships unmodified. |

**Stage 2 — final image (base `node:24-bookworm`):**

| Item | Value | Meaning |
|---|---|---|
| `apt-get install` / Rust install / `ENV PATH` / `WORKDIR` | Same list as §A.11 | Same build environment (the image still builds the full Electron app even though nothing here opens a window). |
| `COPY` (deps) | `package.json package-lock.json`, `npm ci --no-audit --no-fund` | Cached dependency layer. |
| `COPY` (source) | Same as §A.11, plus `COPY relay ./relay` | Relay worker code (Step 16 engine worker). Requires `relay/` in the build context. |
| `COPY --from=relay-runtime` | `/app/relay-python`, `/app/relay-venv`, `/app/licenses` → same paths | Relay runtime from the build stage. The venv lives in the image (read-only), NOT in the `molecule-data` volume — the volume holds the data dir (DB + evidence); the runtime is part of the image, so a container rebuild updates the runtime cleanly. |
| Build | `cargo build --release --manifest-path rust/Cargo.toml && npm run build` | Same as §A.11. |
| `ENV MOLECULE_DATA_DIR` | `/app/data` | Engine data dir (named volume in §A.2). |
| `ENV MOLECULE_WEB_PORT` | `8080` | Web server port inside the container. |
| `ENV MOLECULE_RELAY_PYTHON` | `/app/relay-venv/bin/python` | The engine spawns the Relay worker from this venv, exactly as on the desktop (stdio, HMAC per-launch key) — no new container, no new port, no new network surface. |
| `ENV MOLECULE_RELAY_DIR` | `/app/relay` | Directory holding the Relay worker package. |
| `EXPOSE` | `8080` | Documents the web port (the compose file maps it to `127.0.0.1:8080` on the host). |
| `CMD` | `["node", "scripts/web-server.mjs"]` | The web server (§A.15). |

### A.13 Relay packaging — `relay/requirements-relay.txt` + `.lock`

There is no `relay/pyproject.toml`, `setup.py`, or `setup.cfg` (§A.0).
Packaging is two files:

**`relay/requirements-relay.txt`** — direct pins, exact (not ranges),
user-approved 2026-12-02 (P3, as amended):

| Package | Pin | Note |
|---|---|---|
| `nornir` | `==3.6.1` | Approved. |
| `netmiko` | `==4.8.0` | Approved. |
| `nornir-netmiko` | `==1.1.0` | Approved; amends the originally approved `1.0.1` pin (user decision 2026-12-02). |
| `paramiko` | `==5.1.0` | Approved; LGPL-2.1 — needs the written LGPL record (§A.12). |
| `textfsm` | `==2.1.1` | Step 17 addition (2026-12-03, Dependency Review `MOLECULE_ITSM_STEP17_DEPENDENCY_REVIEW.md`): TextFSM parser. Already in the resolved tree as a transitive dependency of netmiko (`textfsm>=1.1.3`); promoted to direct at the version already resolved. |
| `ntc-templates` | `==9.4.1` | Step 17 addition: community template library. Already transitive of netmiko (`ntc-templates>=3.1.0`); promoted likewise. |

**`relay/requirements-relay.lock`** — hash-pinned lockfile generated
2026-12-02 with `pip-compile` on CPython 3.13.18 (the §A.12 interpreter)
from `requirements-relay.txt`. Installed with `--require-hashes`. Regenerate
with `pip-compile` after any pin change; never hand-edit it.

Still unapproved (Step 17 / deferred) per the P3 record: Jinja2, NAPALM,
`nornir-napalm`, `ncclient`, `nornir-utils`. (See §B.6, P3/P4.)

**`python-sdk/pyproject.toml`** — the Python SDK is a separate package
(`molecule-sdk`, version `0.1.0`, MIT, `requires-python >=3.12`):

| Key | Value | Meaning |
|---|---|---|
| `build-system.requires` / `build-backend` | `setuptools>=68` / `setuptools.build_meta` | setuptools build. |
| `project.name` / `version` / `description` | `molecule-sdk` / `0.1.0` / "Python SDK for Molecule (Phase C skeleton): JSON-RPC over stdio client for the molecule-engine sidecar." | Identity. |
| `project.readme` | `README.md` | Readme file. |
| `project.license` | `MIT` | Licence. |
| `project.authors` | `[{name = "Molecule"}]` | Author. |
| `project.keywords` | `["molecule", "aaa", "json-rpc", "network-orchestrator"]` | Keywords. |
| `project.classifiers` | Python 3, Python 3.12, MIT, OS Independent | Trove classifiers. |
| `project.dependencies` | `[]` | **Deliberately zero runtime dependencies:** stdlib only (`subprocess`, `json`, `dataclasses`, `logging`). See `python-sdk/README.md` "Dependencies" for the justification. |
| `project.optional-dependencies.dev` | `[]` | No dev extras. |
| `tool.setuptools.packages.find.include` | `["molecule_sdk*"]` | Package discovery. |
| `tool.pytest.ini_options.testpaths` | `["tests"]` | Pytest looks in `tests/`. |

### A.14 `rust/Cargo.toml` (+ `Cargo.lock`, `rust/event_catalogue.json`)

**`rust/Cargo.toml`** — the Rust engine crate (`molecule-engine`, `0.1.0`,
edition 2021, MIT): "Molecule local-first AAA engine: auth, RBAC, audit,
secrets, TACACS+/RADIUS service management over stdio JSON-RPC".
Binary: `[[bin]] name = "molecule-engine"`, path `src/main.rs`.

| Key | Value | Meaning |
|---|---|---|
| `features.kafka` | `[]` (empty) | Step 5: Kafka producer is feature-flagged but ships with NO client crate behind it — a real client (rdkafka or a pure-Rust client) is a separate, separately approved decision. The flag exists so a future implementation can compile the producer in without touching the default build. |
| `dependencies.argon2` | `0.6` | Password hashing. |
| `dependencies.totp-lite` | `2.0` | TOTP (MFA). |
| `dependencies.rusqlite` | `0.43`, features `["bundled"]` | SQLite, bundled build. |
| `dependencies.serde` / `serde_json` | `1.0` / `1.0` (serde with `derive`) | Serialization. |
| `dependencies.regex` | `=1.13.2` (exact) | Step 17: promoted to a DIRECT dependency for the check assertion language (§3) and the built-in TextFSM subset interpreter. Already in `Cargo.lock` as a transitive dependency at exactly this version, so the resolved tree does not change. |
| `dependencies.keyring` | `4.2` | OS secret store. |
| `dependencies.aes-gcm` | `0.10` | AES-256-GCM encryption. |
| `dependencies.rand` | `0.10` | Randomness. |
| `dependencies.sha2` | `0.11` | Hashing. |
| `dependencies.uuid` | `1.18`, features `["v4"]` | UUID v4. |
| `dependencies.chrono` | `0.4`, features `["clock"]` | Time. |
| `dependencies.thiserror` | `2.0` | Error types. |
| `dependencies.tracing` / `tracing-subscriber` | `0.1` / `0.3` (features `["fmt", "env-filter"]`) | Logging; `env-filter` is what makes `MOLECULE_LOG` work (§A.16). |
| `dependencies.base32` | `0.5` | Base32 (TOTP secrets). |
| `dependencies.zeroize` | `1.8` | Secret zeroing. |
| `dependencies.data-encoding` | `2.9` | Encoding helpers. |
| `dependencies.libc` | `0.2` | libc bindings (signal handling in `main.rs`). |
| `dependencies.ureq` | `=3.5.2` (exact), features `["rustls"]` | Step 11: Elasticsearch provider HTTP client — ureq + rustls, CONDITIONALLY approved by the user 2026-12-01 on dependency verification with proper cert validation. Verified 2026-12-01 in a throwaway crate outside this repo (see `docs/itsm/MOLECULE_ITSM_ELASTICSEARCH_PROVIDER_STEP11.md` §2): ureq 3.5.2 (MIT OR Apache-2.0), rustls 0.23.46 (Apache-2.0 OR ISC OR MIT), rustls-webpki 0.103.17 (ISC), webpki-roots 1.0.12 (CDLA-Permissive-2.0), ring 0.17.14 (Apache-2.0 AND ISC) — all permissive, no copyleft. Cert validation is the rustls default (webpki roots, standard CA validation): a self-signed cert is refused, an HTTPS handshake to a plain-HTTP endpoint is refused, no insecure defaults, no TLS pinning (D-14). Pinned exactly to the verified version; do not float without re-running the verification. |
| `profile.release.opt-level` | `2` | Release optimization level. |
| `dev-dependencies` | `totp-lite 2.0`, `base32 0.5`, `rusqlite 0.43` (bundled) | Test-only deps (same versions as the main deps). |

**`rust/Cargo.lock`** — locked Rust dependency tree (resolved versions for
every crate in `Cargo.toml` plus transitives). Not hand-edited; regenerated
by Cargo.

**`rust/event_catalogue.json`** — machine-checkable Kafka event catalogue
(registered + proposed event types, counts, topics, payload allowlists).
Generated by `scripts/generate-event-catalogue.py` (§A.15); the catalogue's
own schema is documented in the events schema doc, not here. Listed here
only because it is a JSON config-shaped artifact in the tree.

**`.gitignore` / `.dockerignore`** (config-adjacent, both committed):

`.gitignore` ignores: `node_modules/`, `dist/`, `.molecule/`, `*.log`,
`.DS_Store`, `rust/target/`, `*.db`, `*.db-wal`, `*.db-shm`, `*.db-journal`,
`*.key`, `*.pem`, `__pycache__/`, `*.pyc`.

`.dockerignore` excludes from the Docker build context (anchored patterns,
leading `/` matches only at the repo root, so a nested directory with the
same name is never excluded by accident): `/.git`, `/node_modules`, `/dist`,
`/rust/target`, `/.molecule`, `*.db`, `*.db-wal`, `*.db-shm`, `*.db-journal`,
`*.key`, `*.pem`, `*.log`, `__pycache__/`, `*.pyc`, `.DS_Store`.

### A.15 Scripts / harnesses (`scripts/`)

20 files. All `.mjs` harnesses drive the BUILT engine binary
(`dist/engine/molecule-engine`) over stdio JSON-RPC with fresh throwaway
data dirs unless noted. Common pattern in the step verify drivers: Part A =
engine checklist over stdio; Part B = headless Electron under Xvfb + CDP
screenshots against a second throwaway data dir (Steps 7–13), or restart
recovery (Step 14), or design-preview render (Steps 16/17 UI).

| File (lines) | What it does / checks |
|---|---|
| `copy-engine.mjs` (33) | Copies the built Rust engine binary into the Electron production build (`dist/engine/molecule-engine`) so the packaged app can spawn it as a sidecar. If the binary does not exist yet, warns and exits 0 — the Electron build still succeeds and the app reports the engine as "not installed" honestly at runtime. Owned by the Electron agent (Phase C contract). |
| `dev.mjs` (41) | Dev runner: starts the Vite renderer, then Electron pointing at it. No extra dependencies — plain Node child processes. Sets `VITE_DEV_SERVER_URL=http://localhost:5173` for the Electron child; passes through `process.env`. |
| `engine-smoke.mjs` (115) | Engine smoke test for the MVP Docker check. Spawns the built engine over stdio NDJSON JSON-RPC with a fresh throwaway data dir; exercises one real path: `ping` → first-admin → login → health → logout. Exits 0 only when every step returns ok; prints PASS/FAIL per step. No real credentials (the admin is created in a temp dir deleted with it). Sets `MOLECULE_DATA_DIR` to the temp dir. |
| `web-server.mjs` (354) | The Docker web server (§A.2/§A.12): serves the built renderer (`dist/renderer`) over HTTP and proxies JSON-RPC to the real Rust engine (`dist/engine/molecule-engine`), spawned as a stdio child. Node stdlib only, zero new dependencies. Adds no auth of its own, never strips or forges session ids, returns engine responses verbatim. Port from `MOLECULE_WEB_PORT` (default 8080); data dir from `MOLECULE_DATA_DIR`, else `/app/data` if `/app` exists, else `<repo>/.molecule-web-data` (created `0o700`). Constants: `RPC_TIMEOUT_MS 20000`, `HEALTH_TIMEOUT_MS 5000`, `MAX_BODY_BYTES 10 MiB`. Exits 1 if the engine binary or `dist/renderer/index.html` is missing. |
| `docker-check.sh` (bash) | Run by `docker compose up --build` (or directly in a fresh extract). Exits 0 only when both checks pass; fresh throwaway state every run. Exports `ELECTRON_DISABLE_SANDBOX=1`; (1) runs `node scripts/engine-smoke.mjs`; (2) headless Electron start under Xvfb: fresh `HOME` and `MOLECULE_DATA_DIR` from `mktemp -d`, `xvfb-run -a timeout 25 npm start`, waits 18 s, PASS if the app is still running, else FAIL with the last 30 lines of `/tmp/molecule-electron.log`. |
| `generate-event-catalogue.py` (Python) | Generates `rust/event_catalogue.json` by mechanical derivation only (no hand-written entries): registered baseline (168 event_schemas seeds in `rust/src/migrations.rs`); proposed §4 (185 minus 4 audit drops → 181 registered in migration v17); proposed §5 (153, catalogue-only; 28 flipped to registered in migration v18, so 125 remain proposed); Step 16 v18 (58 rows: 28 §5 flips + 30 new); Step 17 v19 (16 rows: `molecule.checks.*` 10 + `molecule.textfsm.*` 6); Step 17 release v20 (1 row: `molecule.relay.credential_rotated`). Emission status "emitted" iff the event appears as a string literal in `rust/src` (outside test modules) or as a `*_EVENT_*`/`CHG_EVENT_*` const value referenced in code (with the v18/v19/v20 `WIRED_*` lists). Payload allowlists from the family slices + `COMMON_KEYS` in `rust/src/events.rs`. |
| `kafka-expansion-verify.mjs` (277) | Kafka-expansion verification driver. Engine-only, fresh throwaway data dir. Covers: migration v17 on a fresh DB (schema version 17, 349 registry rows, 3 new nullable outbox envelope columns); the machine-checkable catalogue (502 entries: 349 registered + 153 §5 proposed, counts agree with the live registry); the 4 audit drops absent and §5 names unregistered; unknown event type / unsupported version refused; the 9 wired emissions (`session_created`, `sla.paused/resumed`, knowledge `submitted_for_review` / `feedback_recorded` / `expired` / `archived`, `approval.delegated`, …). |
| `log-rotation-test.mjs` (126) | Log-rotation unit test (Step 13, D-20). Exercises the compiled `dist/main/log-rotation.js` (no Electron dependency) with a small `maxBytes` so rotation happens fast: writes accumulate, rotation keeps the newest N files and drops the oldest, content survives rotation, total bytes stay bounded, and an unwritable directory marks the log failed without throwing. Usage: `node scripts/log-rotation-test.mjs`; exit 0 when every check passes, 1 otherwise. |
| `step7-verify.mjs` (485) | Step 7 driver. Part A (engine, fresh data dir, in-process loopback stub HTTP server on 127.0.0.1 only): registry, connection CRUD + test outcomes (success / auth-failure / version-refusal / plaintext-non-loopback / HTTPS refusal), mapping validation (S-01/S-03), poller (untrusted held, trusted mirror import, read-only mirror, external refresh, correlation), error taxonomy + rate-limit backoff, per-instance health. Part B: headless Electron screenshots. |
| `step8-verify.mjs` (467) | Step 8 driver. Part A (engine, loopback stub HTTP server mimicking all seven platform adapters' auth, list envelopes, and record shapes from their dossiers): profile + default incident mapping readable and valid (S-01/S-03) per adapter (D-12 order; SMAX gated), instance create guards (below-floor version refused, unsupported auth method refused), connection test success / auth-failure / SolarWinds 406 → …. Part B: headless Electron screenshots. |
| `step9-verify.mjs` (467) | Step 9 driver. Part A: status honesty (rules implemented/available, `laya-onnx` + `onnx-local` not-configured stubs, change-risk gated S-14, D-08 cloud allow-list empty, auto-acceptance empty); feature extraction (allow-list-only, secret redacted); duplicate suggestion + feedback (never auto-applies — the source record is unchanged, second feedback is a CONFLICT); classification abstention + record-version conflict; change-risk abstention with …. Part B: headless Electron screenshots. |
| `step10-verify.mjs` (420) | Step 10 driver. Part A: prototype status honesty (runtime not-configured, ordered load checklist, missing crates, evaluation-only, production wiring blocked, D-08 cloud allow-list empty); checkpoint registry (recommended identity registers as proposed, duplicates refused, non-Apache licence / non-18 opset refused, `intel:admin` only); prototype run (rules) over held-out data reproduces the Step 9 baseline (classification macroF1 …). Part B: headless Electron screenshots (second throwaway data dir, `ELECTRON_DISABLE_SECURITY_WARNINGS=1`). |
| `step11-verify.mjs` (545) | Step 11 driver. Part A (engine + a loopback stub Elasticsearch implemented in the file — Node http server mimicking the ES REST subset the provider uses: `GET /`, `_cluster/health`, index CRUD, `_bulk`, `_search`, `_doc` DELETE, `_delete_by_query`): status honesty on a fresh DB (provider `fts5`, ES not-configured with the Step 11 note, pinned version 9.5.7, OPEN-11-1 bundling gate) + `getConfig` defaults; configure (Model B, loopback stub URL, …). Part B: headless Electron screenshots. |
| `step12-verify.mjs` (547) | Step 12 driver. Part A: migration v14 tables on a fresh DB (`intel.status` carries comparisons/calibrations/gateVerdicts counts; the migration itself is covered by the Rust migration tests, `cargo test --release`); per-use-case thresholds (defaults, set round-trip with previous values, validation, `intel:admin` gating); triage classification end to end (request → suggestion → feedback, never auto-applied → evaluation → feedback summary …). Part B: headless Electron screenshots. |
| `step13-verify.mjs` (678) | Step 13 driver. Part A: migration v15 on a fresh DB (new columns + event registry, via the users/auth surface); `auth.me` identity + role-change visibility; the A-D1-adjacent role-removal guard on the last admin; `users.delete` guards and effects (audit rows survive the delete); the password-change-required flow (temporary password → pending …). Part B: headless Electron screenshots + wedge test. Part B2: heartbeat wedge test (fake engine via `MOLECULE_ENGINE_PATH`). |
| `step14-verify.mjs` (404) | Step 14 driver. Engine-only (Step 14 ships no UI). Covers: migration v16 on a fresh DB (9 seed definitions, 20 `molecule.workflow.*` event types, 424 registry rows, workflow grants); workflow permissions (Operator/Read-Only/Approver); definition create + start + signal + cancel happy path; idempotent re-start (same trigger event id returns `duplicate:true`, one instance); `wait.timer` via `workflow.processTimers`; the NEVER list (approve / verify / `secrets.read` refused `PERMISSION_DENIED` at …). Part B: restart recovery (separate data dir; crash simulation — stop, tamper lease, restart). |
| `step16-verify.mjs` (469) | Step 16 driver. Engine-only (the Relay UI is verified separately by `step16-relay-ui-verify.mjs`). Drives the BUILT binary with the fake worker (`rust/tests/fake_relay_worker.py`, stdlib only) wired via `MOLECULE_RELAY_WORKER` + `MOLECULE_RELAY_PYTHON` — the engine spawns the fake worker, signs job envelopes with the fd-3 HMAC key, and verifies the fake worker's signed results, exactly as it would the real worker. No device is ever contacted. Covers: schema v18 on a fresh DB (58 v18 event types, 407 …); all 37 `relay.*` methods, real job, evidence, permissions. Note: `MOLECULE_RELAY_PYTHON` must be the Step 16 venv Python. |
| `step16-relay-ui-verify.mjs` (309) | Step 16 Relay UI render check. UI-only, two modes, both headless Electron under Xvfb + CDP. Part A — real engine (normal build): seeds a throwaway engine data dir (first admin), launches the BUILT Electron app, signs in via CDP, opens `/app/relay`. The engine now implements `relay.*` (Step 16) and mints the `relay:read` grant for Admin, so the page must render the real Relay page for Admin — the health card, not the permission gate and not fake rows. The stdio call proves the same at the engine level. The permission gate is still covered (…). Part B — design preview (`VITE_DESIGN_PREVIEW=1` build): no login; full page render from preview defaults, read-only submit form, and the not-implemented states. Rebuilds the normal build at the end. |
| `step17-verify.mjs` (700) | Step 17 driver. Engine-only, fake worker (`rust/tests/fake_relay_worker.py`, extended for `precheck.run`) wired via `MOLECULE_RELAY_WORKER` + `MOLECULE_RELAY_PYTHON`; no device is ever contacted. Covers: schema v19 on a fresh DB (16 v19 event types, 424 …); seeds, catalogue; checks (pack validation refusals: bad check name, `interface.status`, missing `on_fail`, block+skip, undeclared `{{}}`, dotted/filter refs, secret parameter value, block/halt line matcher over a sensitive command — the Step 17 amendment guardrail — while a warn one is allowed); `pack.test` + `precheck.run` via the fake worker (the seeded Appendix A pack's pre phase PASSES: its BLOCK/HALT checks are row assertions over the passwords template; only the warn `encryption-service-on` line matcher is unevaluated, with the fifth reason `no_raw_text`); a judgeable pack passes; a failing block check fails; a missing template is unevaluated; inventory collect passes its row check even though show inventory is `COMMAND_REJECTED` on Drones; sensitive snapshots store rows + `raw_sha256` only, never raw text; staleness (new built-in version flags the override, which keeps working); the change gate (create with a pack records the verdict; approve refused while a block check fails OR is unevaluated; execute refused with the check named + evidence id; no-pack changes behave as before); permissions (Operator cannot publish, Read-Only cannot manage, Approver cannot read checks); search (pack/template names indexed, bodies/payloads never indexed); audit chain valid; unknown method refused (`-32601`). Step 17 implementation amendment (2026-12-03): the seeded pack's BLOCK/HALT line matchers were rewritten as row assertions and the passwords template extended with a … (see the file header for the full note). |
| `step17-ui-verify.mjs` (359) | Step 17 Checks UI render check. UI-only, two modes, both headless Electron under Xvfb + CDP (same shape as `step16-relay-ui-verify.mjs`). Part A — real engine (normal build): seeds a throwaway engine data dir (first admin), probes every Step 17 method over the stdio JSON-RPC surface as Admin, then as Approver. A method counts as IMPLEMENTED when the engine answers it — ok, or a domain refusal (`PERMISSION_DENIED` / `VALIDATION_FAILED` / `NOT_FOUND` / …). It counts as NOT IMPLEMENTED only when the …. Part B — design preview (`VITE_DESIGN_PREVIEW=1` build): no login; full page render from preview defaults. Rebuilds the normal build at the end. The UI is written against these method names (Step 17 brief contract). |

### A.16 Environment variables — complete inventory (28 distinct)

Grepped from `rust/src` (`std::env::var`), `src/main` + `scripts`
(`process.env`), `relay/` + `python-sdk/` (`os.environ` / `os.getenv`),
and the compose/Docker files. Each variable is listed once, with every place
it is read and its default/fallback. Variables set inline by compose/Docker
(`MOLECULE_DATA_DIR`, `MOLECULE_WEB_PORT`, `ELECTRON_DISABLE_SANDBOX`,
`MOLECULE_RELAY_PYTHON`, `MOLECULE_RELAY_DIR` in `Dockerfile.web`) are the
same variables listed below.

**Engine (Rust, `rust/src/`):**

| Variable | Read at | Meaning / default |
|---|---|---|
| `MOLECULE_DATA_DIR` | `rust/src/main.rs:47` (`data_dir()`); also `src/main/bridge.ts:230`, `scripts/web-server.mjs:50`, all verify scripts (set to a throwaway dir), `python-sdk/molecule_sdk/client.py:129` (set for the child) | Engine data directory (SQLite DB, evidence, secrets metadata). Empty value is ignored. Default when unset: `$HOME/.local/share/molecule`. In `Dockerfile`: `/tmp/molecule-data` (check image) / `/app/data` (web image). |
| `HOME` | `rust/src/main.rs:52` | Fallback base for the default data dir (`$HOME/.local/share/molecule`); `"."` if `HOME` itself is unset. Also read by `scripts/step17-verify.mjs:89` (`process.env.HOME`) to locate `~/workspace/mol-step16-venv/bin/python3` as the venv Python. |
| `MOLECULE_LOG` | `rust/src/main.rs:109` (`tracing_subscriber` env filter) | Engine log filter. Default `"info"`. (Uses the `tracing-subscriber` `env-filter` feature; this is the engine's log-level control, not `RUST_LOG` — no `RUST_LOG` reference exists in the tree.) |
| `MOLECULE_RELAY_PYTHON` | `rust/src/relay.rs:847` (`resolve_runtime_uncached`) | Python interpreter the engine spawns the Relay worker with. If set and non-empty but the path does not exist → `relay-runtime-not-installed` error naming the path. Fallback order when unset: `<data-dir>/relay-venv/bin/python`, else `python3` on PATH (with a `molecule_relay` import check; present-but-unimportable → `Degraded`, absent → `NotInstalled`). Set to `/app/relay-venv/bin/python` in `Dockerfile.web`. |
| `MOLECULE_RELAY_WORKER` | `rust/src/relay.rs:900` (`resolve_worker_script`) | Exact path of the Relay worker script. Highest priority. If set and non-empty but the path does not exist → no worker found (returns `None`, fail fast). Used by the Step 16/17 verify drivers to point at `rust/tests/fake_relay_worker.py`. |
| `MOLECULE_RELAY_DIR` | `rust/src/relay.rs:916` (`resolve_worker_script`) | Directory holding the worker package. Candidates, in order: `<dir>/worker.py`, then `<dir>/molecule_relay/worker.py`. A set directory holding neither is a misconfiguration: fail fast, no silent fallback to another worker. Fallbacks when unset: `<data-dir>/relay/worker.py`, then `relay/worker.py` beside the engine executable. Set to `/app/relay` in `Dockerfile.web`. |
| `MOLECULE_RELAY_GROUP` | `rust/src/relay.rs:2334` (`worker_relay_group()`); also `relay/molecule_relay/worker.py:500` | The Relay (worker) group this engine's local worker belongs to. Default `"rg-lab"` in both places (engine trims and ignores an empty value). The engine puts this group in the job envelope; the worker reads the same variable from the environment it inherits at spawn and rejects jobs for another group (`wrong-relay-group`). This is NOT the job's CI rollout group (`relay_groups.grp_…`) — a different concept sharing the word "group"; sending the rollout-group id made the worker reject every job (Drones live test 2026-12-03, reported as `MISSING_TARGET_RESULT`). |

**Electron main process (`src/main/`):**

| Variable | Read at | Meaning / default |
|---|---|---|
| `VITE_DESIGN_PREVIEW` | `src/main/bridge.ts:49` (`DESIGN_PREVIEW`) | `"1"` enables the design-preview mode (UI renders from preview defaults without login). Used by the Step 16/17 UI verify scripts' Part B (they build with `VITE_DESIGN_PREVIEW=1`). Any other value / unset = off. |
| `MOLECULE_HEARTBEAT_MS` | `src/main/bridge.ts:127` | Engine heartbeat interval in ms. Parsed as a number; used only if finite and `>= 1000`. Default `30000` (30 s). Heartbeat timeout is a separate constant, `5000` ms. |
| `MOLECULE_ENGINE_PATH` | `src/main/bridge.ts:212` (`resolveEnginePath`) | Override path for the engine binary. Used only if the file exists. Fallback candidates: `dist/engine/molecule-engine` (production, next to main), `rust/target/release/molecule-engine` (dev), `dist/engine/molecule-engine` (app-path fallback). Used by the Step 13 verify Part B2 wedge test with a fake engine. |
| `VITE_DEV_SERVER_URL` | `src/main/main.ts:30`; set by `scripts/dev.mjs:35` and `package.json` `dev:electron` to `http://localhost:5173` | If set, the main window loads this URL (Vite dev server); otherwise it loads the built `dist/renderer/index.html` from disk. |
| `MOLECULE_DATA_DIR` | `src/main/bridge.ts:230` (`dataDir()`) | Same variable as the engine's; the Electron main process passes it into the spawned engine child's environment (overriding whatever the parent had). Falls back to Electron's `app.getPath("userData")` when unset. |

**Web server (`scripts/web-server.mjs`):**

| Variable | Read at | Meaning / default |
|---|---|---|
| `MOLECULE_WEB_PORT` | `scripts/web-server.mjs:44` | Port the Node web server listens on. `Number(process.env.MOLECULE_WEB_PORT ?? "8080")`. Set to `8080` by `docker-compose.web.yml` and `Dockerfile.web`. |
| `MOLECULE_DATA_DIR` | `scripts/web-server.mjs:50` | Same variable; data-dir resolution: the variable first, else `/app/data` if `/app` exists, else `<repo>/.molecule-web-data` (created mode `0o700`). Passed to the spawned engine child. |

**Scripts / Docker check:**

| Variable | Read at | Meaning / default |
|---|---|---|
| `ELECTRON_DISABLE_SANDBOX` | `docker-compose.yml` (inline `"1"`), `Dockerfile` (`ENV …=1`), `scripts/docker-check.sh` (`export …=1`) | Electron runs without its sandbox (required as root in a container). |
| `ELECTRON_DISABLE_SECURITY_WARNINGS` | `scripts/step10/11/12/13/16-relay-ui/17-ui-verify.mjs` (set to `"1"` for the Part B Electron child) | Suppresses Electron security warnings in the headless screenshot runs. Test-only; never set in production config. |
| `HOME` | `scripts/docker-check.sh` (set to a fresh `mktemp -d`) | Test-only: fresh home for the headless Electron start. |

**Elasticsearch / OpenSearch compose (host-supplied secrets):**

| Variable | Read at | Meaning / default |
|---|---|---|
| `ELASTIC_PASSWORD` | `deploy/elasticsearch/docker-compose.yml` (`environment:` + healthcheck `${ELASTIC_PASSWORD:-<default>}`) | Password for the `elastic` user. Supplied from the host environment; the file header says to change it before first start and keep it out of git, and that no generated password file is committed. The healthcheck falls back to a local-only default when unset. **The default value is not quoted in this document** (it is a credential-shaped literal in the source; the value is visible in the repo file itself). |
| `OPENSEARCH_INITIAL_ADMIN_PASSWORD` | `deploy/elasticsearch/docker-compose.opensearch.yml` (same pattern, user `admin`) | Initial admin password for OpenSearch. Same handling as above; healthcheck falls back to a local-only default when unset. **Default value not quoted here**, for the same reason. |

**Python SDK / tests:**

| Variable | Read at | Meaning / default |
|---|---|---|
| `MOLECULE_ENGINE` | `python-sdk/tests/test_smoke_real_engine.py:36` (`os.environ.get("MOLECULE_ENGINE")`) | Path to the engine binary for the SDK smoke test. Test-only; the test skips with "(set MOLECULE_ENGINE to the binary path)" when unset. Default in the test's docstring: `../rust/target/release/molecule-engine`. |
| `MOLECULE_DATA_DIR` | `python-sdk/molecule_sdk/client.py:127–129` | Same variable; the SDK sets it in the spawned engine child's environment from its `data_dir` argument. |

**Relay live tests (`relay/tests/`, all test-only, never run by default):**

| Variable | Read at | Meaning / default |
|---|---|---|
| `MOLECULE_RELAY_LIVE_TESTS` | `relay/tests/test_live_drones.py:22`, `relay/tests/test_live_linux_ssh.py:27` | Gate: live tests are skipped unless this is exactly `"1"`. |
| `MOLECULE_RELAY_DRONES_HOST` | `relay/tests/test_live_drones.py:36` | Drones live-test target host. Default `127.0.0.1`. |
| `MOLECULE_RELAY_DRONES_PORT` | `relay/tests/test_live_drones.py:37` | Drones live-test target port. Default `2223`. |
| `MOLECULE_RELAY_DRONES_USER` | `relay/tests/test_live_drones.py:38` (required, `os.environ[...]`) | Drones live-test SSH user. Required when live tests run; missing → test errors/skips via the required-names check. |
| `MOLECULE_RELAY_DRONES_PASSWORD` | `relay/tests/test_live_drones.py:39` (required) | Drones live-test SSH password. Env only, never committed. |
| `MOLECULE_RELAY_DRONES_HOSTKEY` | `relay/tests/test_live_drones.py:40` (required) | Drones live-test host key, format `"<algorithm>:<fingerprint>"`. |
| `MOLECULE_RELAY_LIVE_HOST` | `relay/tests/test_live_linux_ssh.py:42` (required) | Linux SSH live-test target host. Required. |
| `MOLECULE_RELAY_LIVE_PORT` | `relay/tests/test_live_linux_ssh.py:43` | Linux SSH live-test port. Default `22`. |
| `MOLECULE_RELAY_LIVE_USER` | `relay/tests/test_live_linux_ssh.py:44` (required) | Linux SSH live-test user. Required. |
| `MOLECULE_RELAY_LIVE_PASSWORD` | `relay/tests/test_live_linux_ssh.py:45` (required) | Linux SSH live-test password. Env only, never committed. |
| `MOLECULE_RELAY_LIVE_HOSTKEY` | `relay/tests/test_live_linux_ssh.py:46` (required) | Linux SSH live-test host key, `"<algorithm>:<fingerprint>"`. |

**Not environment variables (checked, absent):** `RUST_LOG` (no reference
anywhere; engine logging is `MOLECULE_LOG`); `dotenv`/`.env` loading (none);
any `MOLECULE_*` variable besides the ones above (full `MOLECULE_` grep
across `rust/src`, `src`, `scripts`, `python-sdk`, `relay` returns only
these). `ES_JAVA_OPTS` / `OPENSEARCH_JAVA_OPTS` / `xpack.*` /
`discovery.type` in §A.3–A.4 are compose-file literals, not host environment
variables consumed by Molecule code.

---

## B. Intent objects (Step 15 and related)

Sources: committed `docs/itsm/MOLECULE_ITSM_STEP15_RELAY_DESIGN.md`
(1,361 lines at HEAD; working-tree divergence noted in §B.5),
`docs/itsm/MOLECULE_ITSM_STEP15_EVIDENCE_DESIGN.md`,
`docs/itsm/MOLECULE_ITSM_STEP15_PACKAGING.md`,
`docs/itsm/MOLECULE_ITSM_DEVICE_MODEL.md` (§§4, 8),
`docs/itsm/MOLECULE_ITSM_OPEN_DECISIONS.md` (Part C, Step 15 items),
`docs/itsm/MOLECULE_ITSM_STEP17_CHECKS_DESIGN.md` (§3, §12),
`docs/phase-c-contract.md`, `rust/src/handlers.rs` / `engine.rs` /
`migrations.rs` / `kafka.rs`, `python-sdk/molecule_sdk/validation.py`,
and `grep -i intent` across `rust/src` and `relay/`
(no hits in `relay/` at all).

**Step 15 was docs-only work.** Its design doc header states:
"Status: DESIGN ONLY — NOT IMPLEMENTED. 2026-12-02. No code, no migration,
no dependency, no worker, no install is authorized by this document."
Every Step 15 intent below is therefore docs-only unless the entry says
otherwise. The one implemented intent in this repo predates Step 15
(the Phase C AAA intent, §B.1).

### B.1 AAA intent — the implemented intent (Phase C)

**What it is:** a vendor-neutral AAA intent: a request to apply an AAA
change (e.g. create a user, set a policy). It is the intent of the Phase C
contract (`docs/phase-c-contract.md` §"Permissions" and §"AAA policies"):
"vendor-neutral intent policies; no vendor renderers in this phase".
Applying an intent always goes through the engine's approval workflow
(`aaa.approvals.request` etc.), which enforces permissions, self-approval
refusal, and audit. **Status: IMPLEMENTED** (engine + Python SDK).

**Shape / fields** — client-side shape check in
`python-sdk/molecule_sdk/validation.py` (`validate_aaa_intent`,
`REQUIRED_FIELDS` / `OPTIONAL_FIELDS`):

| Field | Type | Required? | Meaning |
|---|---|---|---|
| `kind` | string, non-empty | Required | Intent family, e.g. `"aaa"`. |
| `action` | string, non-empty | Required | What to do, e.g. `"create-user"`, `"set-policy"`. |
| `target` | string, non-empty | Required | What the intent applies to, e.g. a username / policy id. |
| `description` | string | Optional | Human description. |
| `parameters` | object (dict) | Optional | Action parameters. |
| `metadata` | object (dict) | Optional | Free metadata object. |

Validation rules (SDK, client-side only — the engine remains the authority;
a valid result here grants nothing): the intent must be an object; required
fields must be present, of the right type, and (for strings) non-empty;
optional fields must be of the right type when present; **any unknown
top-level key is an error** (`"unknown field: …"`). The SDK's
`validate_intent()` returns an `IntentValidationResult` (`valid`, `errors`);
`request_approval()` shape-checks client-side first, then the engine
validates, authorises, and audits.

**Where it lives / is enforced (code):**

- `python-sdk/molecule_sdk/validation.py` — `validate_aaa_intent`,
  `IntentValidationResult`, `REQUIRED_FIELDS`, `OPTIONAL_FIELDS`.
- `python-sdk/molecule_sdk/client.py:466` — `Client.validate_intent()`
  ("Client-side shape check only … The engine remains the authority");
  `client.py:473` — `request_approval(session_id, intent, reason)`.
- `rust/src/handlers.rs:781–786, 3167–3304` — `aaa.policies.list/create/update`
  (see §B.1a); `aaa.approvals.*` methods (approve/reject require a reason;
  self-approval refused by the engine).
- `rust/src/engine.rs:32–33, 97–98, 133, 150, 156` — permissions
  `aaa.intent:read` and `aaa.intent:write` (see §B.1b).
- `rust/src/migrations.rs:2312–2314` — event types
  `molecule.network.aaa_intent_created`,
  `molecule.network.aaa_intent_validated`,
  `molecule.network.aaa_intent_rejected` (v1, registered; see §B.1c).

#### B.1a AAA intent policies — `aaa_policies` (implemented, rules are opaque JSON)

Vendor-neutral intent policies, stored in the `aaa_policies` table
(`rust/src/migrations.rs:125`):

| Column | Type / constraint | Meaning |
|---|---|---|
| `id` | `TEXT PRIMARY KEY` | Policy id (UUID generated by the engine, `crypto::new_uuid()`). |
| `name` | `TEXT NOT NULL UNIQUE` | Policy name (unique; duplicate create → `VALIDATION_FAILED` "AAA policy already exists"). |
| `description` | `TEXT NOT NULL DEFAULT ''` | Description. |
| `rules_json` | `TEXT NOT NULL DEFAULT '{}'` | **The policy rules, stored as opaque JSON.** No rule schema is defined in the engine: `aaa.policies.create` takes a `rules` value (default `{}`) and stores it verbatim; `update` replaces it verbatim. The list endpoint returns it as `rules` (parsed JSON, `{}` if unparseable). No enable/disable flag exists on policies. |
| `created_by` / `created_at` / `updated_at` | `TEXT NOT NULL` | Audit columns. |

Methods: `aaa.policies.list` (gate: `audit:read` or `aaa.intent:read`),
`aaa.policies.create` / `aaa.policies.update` (gate: `aaa.intent:write`).
Create emits `molecule.security.policy_changed` (`policyKind: "aaa"`);
update emits the same with `changedFields`. **There is no
`aaa.policies.delete` method anywhere** (0 hits across `handlers.rs`,
`ipc.ts`, `bridge.ts`, `preload.ts` — per the Continuity Audit §9.5).

#### B.1b `aaa.intent:read` / `aaa.intent:write` permissions (implemented)

Engine-enforced RBAC permissions (`rust/src/engine.rs`, `handlers.rs`,
`search.rs`, `workflow.rs:162`):

- `aaa.intent:read` — read-only access to intents, audit, backups, and ITSM
  incidents, changes, problems, requests, CMDB, catalog, SLA policies, and
  knowledge (D-01; Step 4 reads added). Held by the Read-Only, Approver, and
  Network Engineer-Operator roles (see `docs/itsm/MOLECULE_ITSM_PERMISSION_MATRIX.md`).
  It also gates read paths that mirror other lists (`users.list`,
  `roles.list`, service reads, `audit.list`, search `user`/`device`/`role`
  types) as an alternative to the object-specific admin permission.
- `aaa.intent:write` — gates `aaa.policies.create` / `aaa.policies.update`.
  Held by the Network Engineer-Operator role (and Admin).
- `aaa.apply:request` — the companion permission to *request approval to
  apply* an intent (`aaa.approvals.request`); `change:approve` is the
  approver's permission. These are permissions, not intent shapes.

#### B.1c `aaa_intent_*` events (registered, not emitted)

`molecule.network.aaa_intent_created`, `molecule.network.aaa_intent_validated`,
`molecule.network.aaa_intent_rejected` — registered at v1 in migration v17
(`rust/src/migrations.rs:2312–2314`, schema ids
`molecule.network.aaa_intent_created/v1` etc., "Kafka expansion 2026-12-02:
proposal §4 Table 3"). Per `docs/itsm/MOLECULE_ITSM_EMISSION_CHECKLIST.md`:
"registered, not yet emitted — No backing operation wired in this step".
The engine maps `molecule.network.aaa_intent_*` event types to the Kafka
topic family `aaa_intent` (`rust/src/kafka.rs:432–433`). **Status:
implemented as registry rows only; no code emits them.**

### B.2 Change intent — Step 15 §11 stage 1 / Device Model §8 (docs-shaped, partially implemented)

**What it is:** the human-authored plan for a change. Step 15 Relay Design
§11 ("Intent → render → apply: the pipeline on the existing change methods")
stage 1: **Intent** — `itsm.change.create` + implementation plan (text);
operator / workflow authors it; "Nothing — intent is a human-authored plan.
The Relay never invents intent." Until the Relay exists, every stage below
the intent stays honestly `not-executed` / `not-supported` in the change
record.

**Shape / fields:** there is **no JSON intent schema** for a change intent.
Its documented shape is free text plus structured step rows:

| Element | Where | Fields (as documented) |
|---|---|---|
| Implementation plan | `itsm.change.create` + `implementation_plan` (text) | Free text naming the steps. |
| Change steps | `itsm_change_steps` (per Device Model §8 step 1, citing Change doc §4.1) | Each step names a CI (`ci_id`), an action, and an expected outcome. |
| Authoritative CI set | `itsm_changes.configuration_item_ids_json` | The CI set for the change. |

Scope resolution (Device Model §8, "intent → CMDB → targets", all Core-side
before dispatch; the worker never resolves scope): (1) intent as above;
(2) CMDB lookup — each CI must exist, not be deleted, not be decommissioned,
and be in a lifecycle state that permits work (`active`; a `proposed` CI
cannot be executed against); a failing CI removes itself with a named
reason, and the execution gate refuses if a *required* step's CI is unusable;
(3) blast-radius expansion — read-only, advisory CMDB topology traversal
(`depends-on`/`hosted-on`/`connected-to`, depth cap PROPOSED 10), never adds
a target; (4) endpoint resolution — primary endpoint per capability transport
+ credential reference scoped to that endpoint; missing endpoint/credential →
target unusable (named reason), recorded as `skipped-with-reason`;
(5) platform + capability check against platform facts (§4) and the
capability declaration (§6); unsupported → `not-supported` for that step
(`dryRunSupported` / `backupSupported` already exist on
`itsm_change_steps`; a per-step capability-support record is PROPOSED for
v18); (6) Relay Group routing — device's group (§7); no group → no dispatch
(fail closed); (7) envelope — Core builds the Relay Design §3 envelope with
the resolved `managementEndpointRef`, target CI id, capability, and plan ref.

**Status: docs-only as an "intent" concept; the underlying change machinery
is implemented.** `itsm.change.create` and the `itsm_changes` /
`itsm_change_steps` tables exist in the engine (Step 14 and earlier), but no
code defines or validates a change-intent object — the plan is text, and the
steps are rows. The Relay stages below the intent (render, precheck,
dry-run, backup, apply, verify, rollback — §11 stages 2–8) are Step 16+
work; at HEAD the engine's `relay.job.submit` refuses
`RELAY_NOT_IMPLEMENTED` per the design's ground-truth section (re-checked at
`deaec11`), and the honest states are `execution_state: not-executed`,
`verification_state: not-verified`, `rollback_state: not-required`
(or `not-supported`), `dryRunResult: null`, `backupRef: null`.

**Adjacent, not an intent:** the §12 render whitelist schema
(`render-schema/v1`) — the schema Core validates *rendered plans* against.
Top-level CLI shape: `{ "schema": "render-schema/v1", "platform":
"ios | ios-xe | nx-os | eos | junos | fortinet | paloalto", "lines":
[{ "text": "…", "kind": "command" }], "forbiddenFound": [] }`
(renderer self-report; Core re-checks independently). A plan is data, not a
command; it is never applied directly from the renderer. This is a
*plan* schema, not an intent schema, and it is docs-only (A2: "This doc
designs the render capability and the whitelist schema; no renderer code
exists"). Full allow/deny rules are in Relay Design §12.2 (credential lines,
management-access lines, local-emergency-access removal, shell escapes,
`!`-smuggled commands, >512-char lines (PROPOSED), unknown stems,
destructive stems `reload` / `write erase` / `erase` / `format` / `delete` /
`request system reboot`; NETCONF/YANG allow-listing is OPEN-15-2).

### B.3 A1 — First platform / first intent (open decision, not a schema)

**What it is:** a Step 15 open decision item (OPEN-DECISIONS Part C),
not an intent object and not a schema. Question: which vendor platform is
the first Relay platform, and which intent (which change type) is the first
end-to-end Relay execution?

- **Status: PARTIALLY DECIDED** — platform: **IOS-XE** (user decision,
  2026-12-02). **Intent still OPEN.** The user's pick of the first intent
  (which change type is the first end-to-end Relay execution) is awaited.
- **Candidates for the platform** are the seven Molecule AAA vendors (IOS,
  IOS-XE, NX-OS, EOS, Junos, Fortinet, Palo Alto). The pick should weigh:
  driver maturity (Netmiko 4.8.0's regularly-tested tier is 8 platforms —
  the first platform must be one of them); whether the platform's NAPALM
  driver is a core driver (`eos`, `ios`, `iosxr`, `iosxr_netconf`, `junos`,
  `nxos`, `nxos_ssh` ship with NAPALM 5.2.0) or a community driver (out of
  scope until separately reviewed); and lab-device availability for
  verification.
- **Design docs:** Device Model §4; Dependency Review §2.2/§2.4. (Device
  Model §4 also records "First platform / intent (A1, OPEN)".)
- **No shape/fields exist** for the first intent, because it has not been
  picked. Any field list would be invented; see "Not documented".

### B.4 Step 17 check-template `intent.*` variables (docs-only template namespace)

**What it is:** in the Step 17 checks design
(`docs/itsm/MOLECULE_ITSM_STEP17_CHECKS_DESIGN.md` §3), check assertions are
templated with the change parameters, and the template namespace is called
`intent`: e.g. a typo in `{{ intent.vlan_idd }}` is an error, not an empty
string (sandboxed Jinja, `StrictUndefined` — as in VireoNet). `where`
filters are field → regex, templated with the change parameters the same
way. The check context "carries the intent, NetBox and AWX handles, backups,
baseline, locks, and a `run_commands` hook" (§12.1, describing VireoNet's
System 1, the reference implementation — not Molecule code).

**Fields:** the design names **one** example field, `intent.vlan_id`
(and its typo `vlan_idd`). No enumerated list of `intent.*` fields exists in
the design; the fields are per-change-type parameters (e.g. a VLAN change
carries a VLAN id). The Step 17 checks themselves (assertion language,
`pack.test`, `precheck.run`, the change gate) **are implemented** in the
engine (`rust/src/checks.rs`, Step 17 verify driver), but **no `intent`
identifier appears in `rust/src/checks.rs` or `rust/src/itsm.rs`**
(`git grep -i intent` over those files: 0 hits), so whether the engine's
check evaluator exposes an `intent` object at runtime could not be confirmed
from code in this pass — see "Not documented".

**Status: docs-only as an intent namespace.** (The `{{ intent.… }}` syntax
is a design-doc convention; the implemented Step 17 check language's
parameter mechanism is documented in the checks schema doc, not here.)

### B.5 The `facts` object — related, not an intent (committed state)

Included because the task's Step 15 sources touch it. The per-target job
result in Relay Design §4.4 (committed, updated by issue #13) carries,
among other fields, `"failureKind"`, `"failureCode"`, `"evidenceRefs"`,
`"configHashes"`, `"timing"`, `"summary"`, and a top-level `"facts"`
field — **"inventory.collect only; absent elsewhere"** — plus a rule
that "`facts` is top-level and mandatory for `inventory.collect`" — Core
reads top-level facts when it stores the job outcome and updates
`device_platform_facts`; `baseline_eligibility` and `compareBaseline` read
the stored top-level facts; a worker emitting facts only under
`details.facts` is out of contract (Core tolerates that shape as a fallback
and stores them top-level, but the shape must not be relied on). The note
records that the pre-fix real worker emitted `details.facts` only, so
completed inventories stored `"facts": null` and every `compareBaseline`
refused with `VALIDATION_FAILED` (verified live on Drones EOS + IOS-XE,
2026-12-03). The matching committed code changes are in
`relay/molecule_relay/capabilities.py` (emits top-level `facts`, built by a
three-layer `build_inventory_facts`) and `rust/src/relay.rs` (resolves
top-level `facts`, falling back to `details.facts`, empty object counts as
absent). The facts object is the three-layer shape of 03 §B.1
(`schema_version: 1`, `vendor`, `platform`, `common`, `vendor_specific`,
`source`) — the flat `platform` / `platformVersion` / `model` / `serial`
shape in the doc note is the legacy form, normalised on ingest.

**The three-layer facts model** (common normalized facts / vendor-specific
facts namespaced by vendor+platform / original source facts retained) is the
user's #13 recommendation (2026-12-03, recorded in memory): it is a
proposal, not a committed schema, and its scope (in-flight fix vs. follow-on
design item) is still pending. No three-layer facts shape exists in the
committed tree. Do not document it as committed.

### B.6 Items checked and found NOT to be intents

The task named W3/W4/W5, R1/R3/R4/R6/R7, P4 as candidates. None of them is
an intent or references an intent shape. They are Step 15 open decision
items in `docs/itsm/MOLECULE_ITSM_OPEN_DECISIONS.md` Part C (all OPEN
unless noted), and they are recorded here only so the check is auditable:

| Item | What it actually is | Status |
|---|---|---|
| W3 — Workflow scheduler | How scheduled/recurring workflows run (outbox-adjacent timer sweep in Core vs. a workflow-owned timer table; `workflow_timers` exists from migration v16 but only for `wait.timer`/`wait.window` inside a running instance, not schedule-driven starts; who may create a schedule). The Step 14 seed `wf-scheduled-config-backup` fires on `itsm.change.scheduled`; a true "every night at 02:00" trigger does not exist. | OPEN |
| W4 — Notification topic | Which Kafka topic (and fan-out) workflow-emitted notifications use; reconcile with approved topic `molecule.itsm.notifications.v1` (OPEN-10's fan-out/inbox question: group references → individual members; in-app inbox vs. delivery channel). Until resolved, `notification.send` steps enqueue `itsm.notification.sent` and the Kafka mapping stays unreconciled. | OPEN |
| W5 — `sla_breached` alias | Whether `itsm.incident.sla_breached` (marked superseded in Step 6) is aliased to the current SLA breach event or left superseded. Step 14 seed `wf-sla-breach-followup` fires on `itsm.sla.breached`. An alias would be a registry entry + a test, not a second event type. | OPEN |
| R1 — Gateway shape | What the `molecule-gateway` binary's shape is (single binary vs. split; what it forwards vs. what it decides). Fixed constraint: the gateway forwards and never decides (Relay Design §1.2, Threat Model T10). Open details: whether its forwarding log must be mirrored into Core's hash-chained audit (OPEN-15-T10) and how it reports Relay health. | OPEN |
| R3 — Async stance for the gateway | Whether the gateway uses an async runtime (tokio) or std threads / thread-per-connection. `tokio` was evaluated and NOT adopted for the engine in Phase C; re-adoption (even for the gateway only) needs explicit approval and a fresh crate review. | OPEN |
| R4 — Credential delivery (remote) | How a per-job credential is delivered to a remote Relay such that the gateway cannot read it. Construction undecided: the credential travels inside a blob encrypted to the Relay (Relay Design §3.5), but the exact construction (which key, established at enrolment — ties to R6 — and which envelope the blob uses) is undecided. Local mode is designed (pipe-only from Core's secret store). | OPEN |
| R6 — PKI / rotation / revocation | How Relay identities are issued (internal CA vs. operator-supplied CA), rotated, and revoked — and how fast revocation takes effect. Enrolment is human-approved (Step 14 seed `wf-relay-enrollment-approval`); the certificate mechanics behind it are this item. | OPEN |
| R7 — Windows / gNMI / Redfish scope | Whether Windows hosts, gNMI, and Redfish are in Relay scope, and if so when. Step 15 covers CLI (Netmiko), candidate-config (NAPALM), and NETCONF (ncclient) only; the others are separate transports with separate libraries and capability tables — a new dependency review + new capability declaration each, not an extension of the CLI path. | OPEN |
| P4 — Scrapli (deferred) | Whether Scrapli (`scrapli` / `scrapli2` / `nornir-scrapli`) is adopted for the Relay. Recommendation is DEFER: re-evaluate after the 2.0 transition stabilises (which `nornir-scrapli` pairs with which `scrapli2` — NOT VERIFIED, 2025.1.30 failed on import with `scrapli` 2026.10.3; licences NOT VERIFIED). Netmiko covers the first platform; Scrapli is an optimisation, not a blocker. | OPEN (defer recommended) |

Related items not named in the task but in the same Part C table, for
completeness: R2 (where Core runs — OPEN; Core never gains a network
listener, gateway speaks to Core over local stdio NDJSON JSON-RPC, so they
must share a host); A4 (drift baseline rule — OPEN); P2 (Python distribution
— DECIDED Docker-first, 2026-12-02; interpreter pin OPEN-15-P2-2); P3
(per-package approvals — CONDITIONALLY APPROVED, 4 packages; see §A.13).
W1/W2 (workflow consumer via outbox; delegated execution authorization) are
decided and recorded in the Relay Design header, not open items.

**Also checked, no intent found:** `grep -i intent` over `relay/` returns
0 hits (the Relay worker never mentions intent); the Step 15 Evidence and
Packaging docs contain no "intent" definition; `docs/itsm/MOLECULE_ITSM_STEP15_*`
files other than the Relay Design contain no intent shape.

---

## Discrepancies

Code vs existing docs — things that disagree, or that a reader of the docs
alone would get wrong. (Working-tree-only items are marked as such; they are
divergences from the committed tree, not from the docs.)

1. **`aaa.policies` rules have no schema, but docs call them "intent
   policies".** `docs/phase-c-contract.md` and the Continuity Audit describe
   `aaa.policies.*` as "vendor-neutral intent policies", which suggests a
   defined policy/intent shape. In code (`rust/src/handlers.rs:3199–3304`)
   `rules` is opaque JSON stored verbatim (`rules_json`, default `{}`), with
   no validation of its contents at all. There is no rule language, no
   rule-shape doc, and no `aaa.policies.delete`. A reader implementing a
   policy authoring UI from the docs would have no rule fields to render.
2. **Step 15 §11 says `itsm.change.execute` maps to Relay `config.apply`
   "under the delegation (W2)" — but the delegation's validity window is
   unset.** OPEN-15-1 (Relay Design §14): no default delegation-validity
   window is set (§2.3); the UI/Step 16 must propose one. The pipeline table
   presents the mapping as settled while a gating parameter is open.
3. **Step 15 §12's render whitelist names platforms the Relay does not yet
   support.** The `render-schema/v1` platform enum lists `ios | ios-xe |
   nx-os | eos | junos | fortinet | paloalto`, but A1 has decided only
   IOS-XE as the first platform, and the first intent is still open. The
   schema reads as a seven-platform contract; the implementation scope is
   one platform, undecided intent.
4. **The committed Relay Design §4.4 per-target result has no `facts`
   field, but the engine already stores facts for `inventory.collect` —
   RESOLVED in #13 (commit `da99717`).** Before the fix, `rust/src/relay.rs`
   (`evaluate_result`) read `entry.get("facts")` for `inventory.collect`
   and wrote platform facts and emitted the facts event — while the
   committed design doc's §4.4 result shape listed no `facts` key at
   all. The #13 fix added the field to the doc and made it mandatory
   top-level (three-layer facts object, `details.facts` fallback in
   the engine for old workers); doc and code now agree, and the
   pre-fix worker's `details.facts`-only shape (which stored
   `"facts": null` and broke `compareBaseline`, verified live
   2026-12-03) is no longer emitted. See 03 §B.1–§B.4.
5. **`MOLECULE_RELAY_GROUP` default is documented in two places with the
   same value but different authority.** `rust/src/relay.rs:2334`
   (`worker_relay_group()`, default `"rg-lab"`) and
   `relay/molecule_relay/worker.py:500` (`os.environ.get(..., "rg-lab")`)
   each hard-code the default independently; there is no single source of
   truth. They agree today, but a change to one without the other would
   silently break every job with `wrong-relay-group` (the exact failure seen
   in the Drones live test 2026-12-03, then via the rollout-group confusion).
6. **`docker-compose.web.yml` sets `MOLECULE_WEB_PORT=8080` and
   `Dockerfile.web` also sets `ENV MOLECULE_WEB_PORT=8080`.** The two agree,
   but the value is duplicated across two files with no comment noting the
   duplication; changing one without the other changes nothing (compose wins
   at runtime) but leaves a stale value in the image. Same pattern for
   `MOLECULE_DATA_DIR` (`/app/data` in both) and `ELECTRON_DISABLE_SANDBOX`
   (set in `docker-compose.yml`, `Dockerfile`, and `docker-check.sh`).
7. **ES/OpenSearch compose healthcheck defaults vs. the "change before first
   start" instruction.** Both compose files tell the operator to change the
   password before first start, yet both healthchecks embed a fallback
   default password (`${ELASTIC_PASSWORD:-<default>}` /
   `${OPENSEARCH_INITIAL_ADMIN_PASSWORD:-<default>}`), so a container
   started without the variable set still comes up healthy on a known
   default credential. The docs do not reconcile "change it" with "it works
   without changing it". (Default values not quoted here — see §A.16.)
8. **`package.json` `dev:electron` and `scripts/dev.mjs` both set
   `VITE_DEV_SERVER_URL=http://localhost:5173`, while `vite.config.ts`
   fixes the dev port at 5173 with `strictPort: true`.** Consistent today,
   but the URL is duplicated in two places and the port in a third; a port
   change needs three edits.
9. **Step 17 verify driver says `MOLECULE_RELAY_PYTHON` "must be the Step 16
   venv Python", but the engine's fallback chain would silently use
   `python3` on PATH.** `rust/src/relay.rs` `resolve_runtime_uncached`
   falls back to `<data-dir>/relay-venv/bin/python`, then `python3` with a
   `molecule_relay` import check. A verify run with the variable unset could
   pass against a different interpreter than the one the driver intends, and
   nothing in the driver asserts which interpreter was actually used.
10. **The Step 15 design's ground truth (re-baselined at `deaec11`) says
    `relay.job.submit` "still refuses `RELAY_NOT_IMPLEMENTED`" — that was
    true at the re-baseline, but Step 16 has since implemented `relay.*`.**
    The design doc is a snapshot, not a living status page; a reader at HEAD
    must not take its "no Relay tables exist / 358 methods" ground truth as
    current (Step 16 added migration v18, 58 event types, 37 `relay.*`
    methods; Step 17 added v19/v20, and issue #17 added v21 (fortios
    platform, 2 TextFSM templates, fortios-device-health pack), and
    issue #15 added v22 (seed relay-step capability fix). The doc
    itself says it is the design Step 16 builds from, but nothing in it
    marks the ground-truth section as superseded.
11. **`relay/requirements-relay.txt` says the lockfile was "generated
    2026-12-02 with pip-compile on CPython 3.13.18", but the Step 17 pins
    (`textfsm==2.1.1`, `ntc-templates==9.4.1`) were added 2026-12-03.**
    The file header's generation date now covers pins added a day later;
    whether the lockfile was regenerated on 2026-12-03 (as the header's own
    rule requires — "regenerate with pip-compile after any pin change")
    cannot be determined from the file headers alone.
12. **`DOCKER_CHECK.md` §"Step 16 — local Relay" documents the
    `Dockerfile.web` Relay runtime, but `Dockerfile` (the check image) has
    no Relay runtime.** A reader could assume both images carry the Relay;
    only the web image does. The check image's `docker-compose.yml` service
    therefore cannot run Relay jobs, which is consistent with its purpose
    (build + smoke check) but is not stated in either compose file.

## Not documented

Things this pass could not document, and why. Nothing here is guessed.

- **The first Relay intent (A1).** No shape, no fields, no change type: the
  user has not picked it (OPEN-DECISIONS A1: "Intent still OPEN"). There is
  nothing to document until the pick is made.
- **A change-intent JSON schema.** None exists. The change intent is free
  text (`implementation_plan`) plus `itsm_change_steps` rows (Device Model
  §8). If a structured intent object is ever defined for changes, it is not
  in the committed tree or the Step 15 docs.
- **AAA policy rule contents.** `aaa_policies.rules_json` is opaque JSON
  with no schema in code or docs (see Discrepancy 1). No rule fields, rule
  language, or example rules could be documented without inventing them.
- **Whether the engine's Step 17 check evaluator exposes an `intent`
  object.** The Checks design doc uses `{{ intent.<field> }}` template
  variables, but `git grep -i intent` over `rust/src/checks.rs` and
  `rust/src/itsm.rs` returns 0 hits. The runtime template context's actual
  keys were not established in this pass (they live in the checks schema
  doc / `checks.rs`, outside the config+intent brief's sources).
- **The three-layer inventory facts model as a committed schema.** It exists
  only as the user's #13 recommendation and in the uncommitted working tree
  (`capabilities.py` / `relay.rs` facts fix). Its committed shape, field
  list, and versioning/migration rules are not in the tree; the scope
  decision (in-flight fix vs. follow-on design item) is pending.
- **Exact default password literals in the ES/OpenSearch compose
  healthchecks.** The fallback values are visible in the repo files, but
  they are credential-shaped literals and are deliberately not quoted in
  this document. Read them from `deploy/elasticsearch/docker-compose.yml`
  and `deploy/elasticsearch/docker-compose.opensearch.yml` directly if
  needed.
- **Per-script Part A assertion-level detail for Steps 7–14.** Each verify
  driver's header summarises what it checks (§A.15); the full assertion
  list (every `check()` call, every expected value) was not transcribed —
  that would duplicate ~4,000 lines of harness code. The headers plus the
  files themselves are the reference.
- **`package-lock.json` / `rust/Cargo.lock` / `relay/requirements-relay.lock`
  entry-level contents.** These are generated lockfiles (thousands of
  entries). Only their purpose and generation source are documented here;
  individual pinned versions are read from the files themselves.
- **Step 15 Evidence/Packaging docs' record shapes.** The Evidence Design
  (`device_evidence` PROPOSED migration v18) and Packaging doc (Options
  A/B/C, Decision 5) contain no intent definitions and are outside this
  file's brief except where cited (P2/P3/P4, §A.12–A.13). Their schemas
  belong to the evidence/packaging schema docs.
- **Live verification of any compose/Dockerfile behaviour.** Docker is not
  available in the sandbox; no image was built and no compose file was
  run here. All Docker statements are derived from the files' own text and
  their headers' stated verification status (e.g. the ES compose files
  state they were never run in the sandbox).
