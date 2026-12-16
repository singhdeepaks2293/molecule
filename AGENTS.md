# AGENTS.md — Molecule

Guidance for any AI agent or contributor working in this repo.
Keep this file under 200 lines. Detail lives in `README.md`, `DESIGN.md`,
`PRODUCT.md`, and `docs/` — read the relevant doc before changing an area.

## What Molecule is

Local-first, offline-capable network orchestrator. Electron/React/TypeScript
client talks to a Rust engine over stdio JSON-RPC (NDJSON, `apiVersion: "1"`).
The Rust engine is the ONLY authority for auth, authz, policy, accounting,
ITSM, SoT, workflow, and audit, backed by one local SQLite file. A supervised
Python Relay worker executes typed jobs against lab devices. No cloud
service, external database, hosted AI, or broker is required to run it.
Monolithic deployment is first-class; any k3s option comes later and never
replaces it.

## Repo map

- `rust/` — engine: AAA, ITSM, SoT, workflow, checks, GitOps, Relay
  supervisor, vault, Queen, migrations (`rust/src/migrations.rs`),
  event catalogue (`rust/event_catalogue.json`). Tests in `rust/tests/`.
- `src/` — Electron main/preload + React renderer (`src/renderer/pages/`).
- `relay/` — Python Relay worker (`relay/molecule_relay/`), hash-locked
  requirements, tests in `relay/tests/`.
- `scripts/` — build/verify/adoption tooling and its tests.
- `docs/` — architecture, schema reference (`docs/schema/`), status.
- `Dockerfile`, `Dockerfile.web`, `Dockerfile.helper`,
  `Dockerfile.updater`, `docker-compose.web.yml` — Docker web + self-update.
- `examples/`, `python-sdk/`, `deploy/`, `tests/` — fixtures and SDK.

## Build and test (run what your change touches; all of it before push)

```bash
npm install
npm run typecheck
npm run build                 # tsc + vite + copy-engine
npm run test:docker-adapter
npm run test:git-transport-web
cargo test --manifest-path rust/Cargo.toml
python -m pytest relay/tests -q
```

Docker changes also need a real Docker build (or at minimum a COPY audit)
before push — local `cargo test` passing is not enough (see Gotchas).

## Non-negotiable rules

1. **Real or honestly labelled.** Never present simulated, mock, or
   lab-only behaviour as real/production. If it is not implemented, say so
   in code, GUI, and docs. Separate "verified" from "to verify" always.
2. **Engine is the authority.** No auth/authz/policy/SoT decision in the
   renderer, Relay, or an adapter. Adapters normalize and propose;
   Molecule decides. External SoT/ITSM writeback is proposal-only until
   explicitly qualified — no blanket production authorization.
3. **Fail closed.** Unknown check result = `unknown`, never fake-pass.
   Missing credential/endpoint/capability = honest refusal, no silent
   fallback to another driver, endpoint, or transport.
4. **Change safety.** Dry-run first, backup before apply, diff + review,
   approvals with separation of duties, canary where supported, and
   never blind rollback — recovery is designed with the planner and
   gated before production execution.
5. **Secrets by reference only.** Never hardcode, commit, log, or echo a
   credential value in chat, reports, issues, or memory. Refer to secrets
   by name and where they are stored. New credentials go to the vault.
6. **No hardcoded values.** Intent/config/adapter behaviour comes from
   data, schemas, and capability matrices — loud failure on unsupported
   combinations, never a baked-in guess. Modular, class-based code.
7. **Safety is never paywalled.** Policy, kill-switch, and approval gates
   stay in the core. Queen/Laya/RL work is proposal-only: no autonomous
   production dispatch; RL only in an isolated sandbox/twin, promotion
   through validation + policy + shadow + human approval.
8. **Scope stays where the owner put it.** Molecule is its own product —
   do not merge in the standalone Network Orchestrator or other projects.
   A design-only brief does not become a build; each stage needs the
   owner's explicit step.

## Workflow

- Plan first for anything non-trivial: tree untouched while planning,
  plan outside the repo, verified vs to-verify separated.
- Design decisions the owner routes to reviewers need unanimous agreement
  before code; follow the strongest argument, not reviewer identity.
- Implement → E2E verify → push → deploy via GUI Update. Parent verifies
  before anything is pushed. Small logical commits.
- Every action/decision gets a human first-person comment on the relevant
  GitHub issue. Raise new issues when they arise; blockers for an epic go
  as tasks in the one epic issue, not separate issues.
- Close an issue only when fixed AND verified. Before closing, attach a
  step-by-step replication guide in simple language, and update the
  architecture tracker page.
- Finish what is running before starting something new; one issue at a
  time. Report progress while long work runs — silence reads as stuck.
- GUI work is verified in the GUI: open the real URL, screenshot the
  flow, click the button, see the result. Containers-up/health-200 is
  not "working".

## Protocol and device work

- Always test with packet capture: capture the wire (decoded summary +
  saved pcap), study packets before trusting show output/counters/logs.
- Document every capture with the project: symptom, capture evidence,
  root-cause reasoning from the packets, root cause, fix, and the
  verification capture after the fix. Commit the log with the fix.
- Relay device execution is typed operations only, explicit driver
  (SSH/eAPI/tcp-cli/SNMPv3), no fallback. Lab-verified scope is labelled
  as lab scope — it is not production qualification.

## Schema, events, docs

- Schema changes go through migrations; never edit a shipped migration.
- New/changed JSON-RPC methods, events, permissions, intents, and config
  are documented in `docs/schema/` in the same change.
- Keep README status/architecture current when behaviour changes.

## Deterministic hooks

Rules that must never break are enforced by `scripts/hooks/check.py`
(stdlib only, no network), not left to prose:

- `--staged` — blocks staged credential material (private keys, tokens,
  hardcoded password/secret assignments) and forbidden files
  (`.env`, `*.pass`, `*.pem`, `*.key`).
- `--docker-copy` — every `include_str!`/`include_bytes!` file must be
  in the COPY set of every Dockerfile that copies `rust/`; every COPY
  source must exist.
- `--agents` — this file stays ≤200 lines; `CLAUDE.md` imports it.
- `--pretooluse` — Claude Code hook (`.claude/settings.json`): blocks
  commands that echo credentials or write `credential.helper` into
  `.git/config`; after edits it re-runs the COPY/AGENTS checks.

Install the git hook once per clone:
`git config core.hooksPath scripts/hooks`. Run manually any time:
`python3 scripts/hooks/check.py --all`.

## Gotchas

- Embedded files (`include_str!`, fixtures, examples, OpenAPI) must be in
  the COPY set of **every** Dockerfile that builds that binary. Grep all
  Dockerfiles when adding one; this has broken GUI Update builds twice.
- Every GUI promotion recreates the web container and drops extra Docker
  networks (e.g. the lab network). Reattach before debugging Relay
  timeouts/502s — check the network first, not the Relay code.
- Promotion/reload drops GUI sessions. Do not reload away a signed-in
  session you still need.
- Some GUI forms default selects empty and windows to page-load +45 min.
  Pick the CI/endpoint explicitly; restart captures before Execute.
- Long operations need per-method timeout budgets; a generic web-proxy
  timeout has masked successful work as 502s.
- Never stop unrelated operator services on a shared host during test
  setup. Confirm exactly what may be stopped, and what data goes, before
  deleting or replacing anything.
