# Phase 7 — Hardening and Release

> **Revision header**
> **Date:** 2026-12-04 · **Inspection HEAD:** `8542131` ("Automation Studio Gate 1 Revision 5", pushed)
> **Branch:** `main` · **Schema:** v24 · **Status:** DESIGN AND RESEARCH ONLY — not approved, not implemented.
> **Design-only statement:** nothing in this document authorizes implementation. Phase 7 implementation
> requires Phases 2–6 accepted and a separate explicit implementation authorization from the project owner.
> **Verified vs proposed:** claims about current code were verified against `8542131`. Anything labelled
> **NEW / PROPOSED / DESIGN** does not exist in code today.

## 0. Verified baseline (re-verified 2026-12-04)

| Fact | Evidence at `8542131` |
|---|---|
| Existing verification infrastructure: `cargo test --release`, worker pytest, `scripts/step14-verify.mjs` (66 checks), `step16-verify.mjs` (112), `step17-verify.mjs` (159), `kafka-expansion-verify.mjs` (58), relay UI (72), step17 UI (53), `docker-check` (2/2), clippy, `cargo fmt`, TypeScript typecheck, renderer build | Phase 1 commit `229db2f` message (verified counts at that commit) |
| Schema docs live at `docs/schema/` (`01-json-rpc-methods.md`, `04-migrations-rbac.md`, `05-workflow.md`, `SCHEMA_REFERENCE.md`) and are refreshed per phase (Phase 1 refreshed them to 416 methods, schema v24, 122 tables) | `docs/schema/`; `git show --stat 229db2f` |
| Known unverified-on-real-host items (from MEMORY.md, still true): Docker compose up, real KVM VMs, real netlink, Terraform containers, nginx image and TLS compose override were unverified in the sandbox; Containerlab cannot run in the sandbox (no Docker, AF_PACKET EPERM) | MEMORY.md (CloudForge/containerlab notes) — these concern the wider platform, but the same honesty rule applies to Studio claims |
| Known open defects that bound Phase 7 claims: Relay ack defect (#23, real worker never emits `acknowledged`), multi-target nonce-replay (#24), EOS redaction gap (#18), engine over-redaction (#19), pre-redaction running-config hash (#20), seed-workflow empty-params (#15 — fix landed as `d078154`, verify from the handoff) | MEMORY.md; Gate 2 §0.4/§7.4 |
| Release discipline in this repo: one phase at a time, verify the exact built artifact before claiming completeness, push nothing until the parent verifies, comment every action/decision on the relevant GitHub issue in a human voice, close fixed issues only once verified | MEMORY.md (standing instructions); plan §22 |

## 1. Purpose and scope

Prove the whole Studio is safe, correct, and honestly documented, then release it: a security audit, performance
and recovery testing, the full integration suite, UI verification, documentation completion, migration
verification (upgrade path across v24 → v28), and release notes that distinguish implemented / tested /
simulated / unsupported / planned — with nothing represented as working that is not.

In scope: plan §16 Phase 7 + §17 testing strategy + §20 documentation requirements + §21 completion criteria;
the consolidated evidence report; the migration/upgrade verification; the known-limitations list; the release
notes; the final gate review (this programme's readiness report is the design-time counterpart — Phase 7
re-runs the same 15 questions against *implemented* evidence).

Out of scope: new features (any feature found missing in Phase 7 goes back as a new issue/phase, not smuggled
into hardening); fixing #18/#19/#20/#23/#24 (they are separate issues with their own authorization — Phase 7
records their impact on Studio claims honestly instead of fixing them); retention/deletion design (plan §19).
**Scope protection (consolidated correction pass, 2026-12-04).** Phase 7 introduces: no new workflow action
types; no new execution semantics; no new external integration; no new runtime engine; no new approval model.
Any genuinely new feature discovered during Phase 7 is recorded as a separate backlog item requiring separate
architecture review and authorization — it is never implemented inside the release checklist. Phase 7 verifies
the approved contracts from earlier phases; it does not extend them.

## 2. Functional requirements

1. **FR-7.1** Produce the consolidated test-evidence report: every plan §17 test class (unit, integration,
   security, regression, real-device where available) with pass/fail counts, the exact commands run, the exact
   HEAD, and the exact artifact verified. No claim without evidence; no evidence without a command + HEAD.
2. **FR-7.2** Produce all 15 documentation deliverables from plan §20 (architecture spec, canonical schema,
   catalogue reference, expression reference, trigger reference, approval/SoD docs, simulation/publishing
   guide, editor guide, graph editor guide, import/export format, execution/recovery docs, security threat
   model, migration/compatibility guide, test evidence report, known limitations + unsupported list).
3. **FR-7.3** Migration verification: upgrade a database at each prior schema version that Studio supports
   (v22 → v24 → v25 → v26 → v27 → v28, with v23 reserved for #9) and assert: all rows intact, definitions
   readable, enabled pre-existing definitions keep running (Phase 4 §22 P4-OD-2), no data loss, no silent
   rewrites. Downgrade behaviour documented (new tables ignored by older code — §17 of each phase doc).
4. **FR-7.4** UI verification: structured editor, graph editor, approval queue, simulation view, run view —
   exercised end-to-end against the real engine (not mocks) on the target platform(s); the pixel/layout audit
   pattern used for the Drones/Relay work applies here (verify the exact built renderer, not a screenshot of
   a mock).
5. **FR-7.5** Release notes: feature list, the one new dependency (`@xyflow/react` — licence, bundle impact,
   version, advisories), migration notes (including the OD-12 event-ordering change: `failed` before
   `compensation_completed`), known limitations, unsupported capabilities (labelled honestly), and the
   webhook exclusion (no webhook surface in v1).
6. **FR-7.6** A final "honesty pass": grep the UI and docs for any representation of an unsupported
   capability as working (`automation.render`, rollback actions, webhooks, cron, subflows, `matches` if
   deferred, `changed` if deferred, exactly-once external execution) and remove or label every hit.
   Unsupported capabilities must appear in the catalogue with `supported: false` + `supportNote`, never as
   executable actions.

## 3. Non-functional requirements

- **Evidence discipline (plan §22.4):** every report distinguishes implemented / unit tested / integration
  tested / simulated / tested against a real device / not tested / unsupported / deferred. Never claim
  successful execution from a mock or simulation. Never claim a migration is verified without testing the
  actual upgrade path.
- **Reproducibility:** the full verification suite runs from a clean checkout with documented commands; the
  evidence report records the commands, HEAD, and results so a second person can reproduce them.
- **Performance budgets (PROPOSED, to confirm — see §22 P7-OD-2):** editor opens a 500-step definition in
  < 2 s on the reference host; `workflow.advance` p99 within the existing guard behaviour; maintenance +
  invoker ticks each complete in < 5 s under normal load; simulation of the Gate 5 pathological definition
  fails fast (limit error) in bounded time. These are budgets to measure, not guarantees to assert without data.
- **Release safety:** no release is cut from a dirty tree; the release commit is verified (HEAD, `git status`
  clean, `ls-remote` match) before any push, per repo discipline; pushes require explicit owner approval.

## 4. Architecture and component responsibilities

| Component | Responsibility in Phase 7 |
|---|---|
| Rust engine | No new features; hardening fixes only (see §5) — each fix is a separately-reviewed change with its own test |
| Electron main | No new features; lifecycle/tick behaviour verified under restart/kill scenarios |
| React renderer | No new features; UI verification + honesty pass |
| Python SDK | Version bump, changelog, SDK docs; no new authority |
| SQLite | Migration verification only; no new migration in Phase 7 unless a hardening fix requires one (then it is v29, revalidated) |

## 5. Rust engine responsibilities

- **Hardening fixes only.** Any defect found by the Phase 7 audit is fixed as a minimal, reviewed change with
  a regression test; a fix that changes semantics (e.g. a fencing or idempotency change) requires re-running
  the affected Gate acceptance tests (Gate 2 A1–A8, Gate 3 A1–A7, Gate 4 A1–A5, Gate 5 A+B) — not just the
  new test.
- **No new RPCs, no new tables, no new permissions** in Phase 7. If a security finding appears to force one,
  that is a scope change, not a Phase 7 fix: it is recorded as a separate backlog item, requires separate
  architecture review and explicit owner approval before any implementation, and is never implemented inside
  the release checklist. (CORRECTED — the previous "unless a security finding forces one" wording was a
  loophole that could smuggle a feature into hardening.)
- **Audit of the audit:** verify the hash chain end-to-end over a Studio-heavy database (transitions, verdicts,
  approvals, simulations, publishes, ticks); verify that no `let _ =` discarding of audit results remains on
  workflow paths (OD-19 completion check).

## 6. Electron main-process responsibilities

- **Lifecycle verification:** kill/restart scenarios — engine crash during a run, main crash during a tick,
  engine restart with a live main (token re-establishment requires re-spawn — verify the behaviour, don't
  assume it), app quit during an invoker tick (tick stops cleanly, no partial tick resumes after quit).
- No new main features.

## 7. React/TypeScript renderer responsibilities

- **UI verification:** the full authoring loop in both editors, approval queue decisions, simulation runs,
  publish flow, run-view + reconciliation UI — all against the real engine, in the built app (not dev-server-only).
- **Honesty pass (§2 FR-7.6):** remove or label every unsupported-as-working representation; verify every
  button that looks executable is backed by an engine capability (clicking it with the capability absent must
  produce an engine error, not a renderer fake-success).
- **Accessibility + responsiveness pass:** keyboard operation of both editors, focus visibility, large-definition
  rendering (500 steps), error-message clarity (field path only for secrets).

## 8. Python SDK responsibilities

- Version bump + changelog covering the new workflow RPCs (catalogue, simulate, publish, approvals,
  schedules, reconcile, recover); SDK docs updated; SDK test suite green against the release engine.
- No new SDK authority.

## 9. SQLite schema and persistence requirements

- **No new migration in Phase 7.** If a hardening fix appears to require one (then v29, additive only,
  revalidated numbering at the time), that is a scope change under §5: separate backlog item, separate
  architecture review, explicit owner approval — never implemented silently inside Phase 7. (CORRECTED as
  in §5.)
- **Migration verification matrix (§2 FR-7.3):** for each upgrade step v22→v24→v25→v26→v27→v28: row counts
  before/after per table, definition readability (all seeds + a canonical v1 definition), instance
  executability (a pre-upgrade `running` instance resumes correctly after upgrade), approval/simulation/
  schedule row integrity. The matrix is a test artefact, not a narrative — each cell has a command + result.
- **Downgrade documentation:** what happens if the database is opened by older code (new tables ignored;
  `published_version` ignored; schedules inert) — documented, tested by opening a v28 database with the v24
  engine in a scratch copy (never the live database).

## 10. JSON-RPC API requirements

- **No new methods in Phase 7.** Final API review: every `workflow.*` method has a schema-doc entry with
  params, permission, response shape, and error codes; every error code in the docs is reachable by a test;
  no undocumented method exists (diff the handler table against the docs).
- **Compatibility check:** all Phase 2–6 methods keep their signatures; any breaking change found here is
  a release blocker, not a quiet fix.

## 11. Event and outbox requirements

- **Event-contract audit:** every `molecule.workflow.*` event type emitted by Phases 2–6 exists in
  `event_catalogue.json` with a version; every event type in the catalogue is emitted by at least one tested
  path or marked planned; payloads are secret-scanned (spot-check with adversarial payloads through each
  emission path).
- **Outbox behaviour under load:** bounded dispatch, retry discipline, no duplicate delivery beyond the
  documented at-least-once contract; the OD-12 ordering change (`failed` before `compensation_completed`)
  is verified by a consumer-visible test.

## 12. Authorization, permissions and SoD requirements

- **Permission audit:** list every `workflow.*` permission, its role grants, and every RPC that checks it;
  verify no RPC is missing its check (negative test per method: call without the permission → refused);
  verify `system:maintenance` holds exactly `workflow:recover`, `system:invoker` exactly its one method,
  `system:workflow` cannot approve/decide/publish.
- **SoD re-verification:** re-run the full Phase 3 SoD matrix against the release build; verify no Phase 4–6
  change introduced an approval bypass (especially: simulation must not create real approvals; the invoker
  must not decide; the graph editor must not approve).

## 13. Audit requirements

- **Chain verification:** recompute the hash chain over the release-test database; verify no gaps, no
  unaudited transitions (sample transitions and trace each to an audit row).
- **Completeness:** approval decisions, reconciliation verdicts, publish decisions, tick summaries, and
  refused operations (failed publish attempts, forged approvals, stale writes) are all present in the audit log.
- **Retention:** audit retention is unchanged (no deletion design in v1 — plan §19).

## 14. Failure handling and recovery

- **Recovery test suite (final):** kill the engine at each Gate 2 crash point + mid-parallel (Gate 3 P-1–P-7)
  + mid-compensation + mid-publish + mid-tick; after restart, recovery classifies correctly, no duplicate
  side effects, no lost node rows, no committed-but-unaudited transitions. Each scenario is a named test
  with a recorded outcome, not a narrative claim. **Stale `in_progress` recovery (M5)** is an explicit
  acceptance test: every scenario R-1–R-8 in `phase-2-to-final-contract-matrix.md` §5 runs as a kill-test
  (crash after lock/before request, during request, after external success/before outcome tx, mid-outcome
  tx, adapter crash after applying the effect, engine crash while the adapter is `in_progress`, stale
  `in_progress` beyond the backoff cap, `partial_effect` discovery) — asserting the classification, the
  fencing of the previous owner, the absence of duplicate dispatch, and the escalation to
  `reconciliation_required` where specified. **Parallel failure / uncertainty / compensation / late
  reconciliation (B5)** is an explicit acceptance test: failFast true + uncertain branch (parent node fails,
  instance waits in `needs_intervention`, compensation starts only after resolution), failFast false join
  suspension, compensation-step uncertainty pausing compensation, and late-reconciliation verdicts for
  terminal phases refused with `LATE_RECONCILIATION_REFUSED_TERMINAL`.
- **Timeout/cancellation final check:** cancel a parallel run mid-flight (branches cancel atomically,
  completed branch outputs retained, uncertain branches reconcile); timeout an approval (rejects, never approves).
- **Windows/POSIX:** the maintenance-token transport and the invoker are verified on both POSIX and Windows
  paths to the extent the lab allows; any platform gap is recorded as a known limitation, not assumed away.
  (Gate 1 blocker #1 — the exact Windows handle-delivery mechanism — must have been resolved in #28 long
  before Phase 7; Phase 7 verifies the implemented mechanism, it does not design it.)

## 15. Security boundaries and threat model

- **Final security audit (internal, design + code):** re-run the plan §17.3 security tests as a suite —
  direct RPC bypass, NEVER-list bypass, unauthorized catalogue action, secret marker injection, secret value
  leakage (definitions, outputs, errors, logs, diffs, outbox, audit, simulations), forged approval,
  self-approval, approval timeout bypass, webhook replay (not applicable — no surface; assert the absence),
  invalid webhook token (not applicable), oversized webhook request (not applicable), definition-size bypass,
  excessive nesting/branches/iterations, stale definition writes, duplicate side effects after lease expiry.
  Each item gets a pass/fail + evidence pointer. Items that are "not applicable" (webhooks) are recorded as
  such with the reason (excluded from v1), not silently dropped.
- **Threat-model update:** the Phase 2–6 threat models are consolidated into the single Phase 7 threat model
  (plan §20 item 12); residual risks are listed explicitly (core-dump token capture, in-launch token replay,
  secret-scanner incompleteness against arbitrary secrets in innocent-looking text, Relay #23/#24 defects
  and their Gate 2 mitigation boundary, same-UID active attack exclusion, privileged-admin exclusion).
- **Dependency audit:** `@xyflow/react` licence/bundle/advisories (Phase 6 evidence re-checked at release
  versions); no other new dependencies; `Cargo.lock` / `package-lock` reviewed for unexpected additions.

## 16. Concurrency and performance considerations

- **Load/stress (final):** Gate 5 bounded execution stress re-run against the release build; invoker +
  maintenance ticks under a loaded instance set (many runnable instances, many due timers/schedules);
  concurrent decide/advance/reconcile races (double-decide, stale-fence, concurrent schedule fire) — each
  with an asserted outcome.
- **Resource limits:** log volume under a pathological run (2,000 entries/run cap, 4,000 chars/output cap)
  verified not to grow the database unboundedly; outbox backlog behaviour under a burst verified (bounded
  dispatch, no unbounded memory growth in the engine).

## 17. Backward compatibility and migration strategy

- **The Phase 7 migration guide (plan §20 item 13)** consolidates the per-phase notes: v24→v28 upgrade
  path, pre-existing enabled definitions (keep running; re-enable gated), event-ordering change (OD-12),
  catalogue v1→v2 and v2→v3 opt-in upgrades (CORRECTED in R7 — was "v1→v2" only), schedules pin published versions only, placeholder `wait_approval`
  nodes from Phase 2 (no retro-fitted approvals — Phase 3 §17), webhook absence, and the downgrade notes (§9).
- **Compatibility risks closed out:** every risk in the dependency register marked as a migration/compat
  risk is either tested shut or listed as a known limitation with a workaround. No open compat risk ships
  silently.

## 18. Testing and verification strategy

- **Full regression:** `cargo test --release`, worker pytest, step14 (66) / step16 (112) / step17 (159) /
  kafka-expansion (58) / relay UI (72) / step17 UI (53) verify scripts (counts re-baselined at release —
  the numbers in §0 are the Phase 1 baseline, not a promise), clippy 0, `cargo fmt` clean, TypeScript checks
  clean, renderer build passes, `docker-check` where applicable.
- **Gate re-runs:** Gate 5 A+B, Gate 2 A1–A8, Gate 3 A1–A7, Gate 4 A1–A5 — all re-run against the release
  build, not just at their phase.
- **Corrected-contract re-runs:** the version-resolution matrix (contract matrix §3 — published-version
  execution, draft-never-executes, grandfathering), the request-processing threat matrix (§4, T-1–T-9),
  the outcome/retry/recovery tables (§5, incl. stale `in_progress` R-1–R-8), the parallel/compensation/
  late-reconciliation lifecycle (§6), the secret data-flow matrix (§7, incl. human-task fields and
  export/import), editor catalogue pinning (M2), the invoker-token transport (M3, incl. negative tests),
  the Relay slot-hold rule (M4), and the incident caps (M6) — each re-run against the release build with
  recorded evidence.
- **NB-1 (R7; DECIDED option (b), 2026-12-05, R8):** the Relay refusal tests (definition validation + dispatch defence-in-depth, incl. the parallel-branch refusal `ADAPTER_NOT_RETRYABLE_IN_PARALLEL`) are re-run
  against the release build; the worker-dedup tests (durable mapping, restart-safe dedup, query-by-id reconciliation) do NOT replace them — the owner chose option (b), not option (a) (option (a) is deferred to v1.1) — the release
  is never accepted on the seed declaration alone.
- **Real-device testing:** Relay-mediated runs against lab targets where available (FortiGate/EOS/IOS-XE —
  reconfirm availability before testing); label every result honestly (real device vs mock vs simulated).
  Do not claim physical-device validation if only mocked/simulated tests ran (plan §17.5).
- **Release gate:** the release is cut only when §20 criteria all pass and the owner approves the release
  (separate from architecture approval and from implementation authorization).

## 19. Dependencies on earlier phases

| Dependency | Status |
|---|---|
| Phases 2–6 implemented, verified, and accepted in sequence | Designed in this programme; implementation is separately authorized per phase |
| All 15 plan §20 documentation deliverables drafted across Phases 2–6 | This phase consolidates and completes them |
| Gate 1 formally approved (#28 closed) | Required long before Phase 7 |
| Gates 2–4 approved | Required before Phase 2 implementation |
| All open decisions in `phase-2-to-final-open-decisions.md` resolved or explicitly deferred with owner agreement | Required — see the readiness report |

## 20. Acceptance criteria

1. All tests pass (unit, integration, security, regression, Gate re-runs) against the release build at a recorded HEAD.
2. Clippy clean, Rust formatting clean, TypeScript checks clean, renderer build passes.
3. Migration upgrade tests pass (v22→v28 matrix, §9).
4. No unsupported capability is represented as working (honesty pass, §2 FR-7.6).
5. Known limitations are documented (including #23/#24 impact, webhook exclusion, platform gaps).
6. All 15 plan §20 documentation deliverables exist and match the built behaviour.
7. Release notes complete (features, the one new dependency with licence/bundle/advisories, migration notes, limitations).
8. Owner approves the release (separate decision).
9. **Exit-criteria evidence (consolidated correction pass, 2026-12-04).** No criterion in this section
   passes without evidence. The evidence report (FR-7.1) contains a pass/fail entry with a command + HEAD
   for each of: migration and upgrade safety; historical-definition compatibility; catalogue-version
   compatibility (v1/v2/v3 pinning and explicit upgrades); published-version execution (contract matrix
   §3, incl. draft-never-executes and grandfathering); adapter idempotency and reconciliation; recovery
   of stale `in_progress` records (R-1–R-8); parallel branch failure and uncertainty; compensation and
   late reconciliation; secret-data controls (contract matrix §7); human-task security (M1); authorization
   and separation of duties; audit integrity; simulation isolation; schedule and lifecycle recovery;
   UI/engine consistency; unsupported-feature honesty; performance and resource limits; security and
   pathological-definition tests.
10. **No new feature smuggled in.** The release contains no workflow action type, execution semantic,
    external integration, runtime engine, or approval model introduced solely in Phase 7; anything of that
    kind found during Phase 7 is listed as a separate backlog item requiring separate architecture review
    and authorization.

## 21. Explicit exclusions and limitations

- No new features in Phase 7. Anything found missing becomes a new issue/phase.
- No fixes to #18/#19/#20/#23/#24 inside this phase (separate issues; their impact is documented, not hidden).
- No retention/deletion design (plan §19).
- No performance guarantees beyond measured budgets (§3) — unmeasured performance is not claimed.
- Real-device validation only where lab targets were actually available and run.

## 22. Open decisions requiring project-owner approval

| ID | Question | Recommendation | Notes |
|---|---|---|---|
| P7-OD-1 | Release scope: v1 as Phases 1–7, or hold any phase's scope for v1.1 (e.g. if `itsm.incident.create` dedup cannot be proven — Phase 6 §16)? | Release v1 as Phases 1–7 with the known-limitations list; any unproven capability is labelled unsupported, not shipped as working | The release must not wait indefinitely for a single capability; labelling honestly is the mechanism. |
| P7-OD-2 | Performance budgets (§3): adopt the proposed budgets as release gates, or measure-and-record only (no gate)? | Measure-and-record in v1; budgets become gates in v1.1 once there is baseline data | Gating a release on budgets with no baseline data risks blocking on noise. Owner confirms. |
| P7-OD-3 | Real-device validation scope for release: which lab targets must pass before release, vs "tested where available"? | FortiGate + EOS + IOS-XE Relay paths exercised where available; release is not blocked on lab unavailability, but the evidence report must say exactly what ran where | Blocking a release on a lab that may be down conflates availability with correctness; honesty (exact labelling) is the control. |
| P7-OD-4 | Documentation home: consolidated Studio docs under `docs/architecture/automation-studio/` + `docs/schema/` (as built), or a separate user-facing Studio manual? | Keep the architecture docs where they are; add the user-facing guides (editor, simulation, triggers) as `docs/` user guides in this phase | A separate manual is a new deliverable needing its own ownership; the plan §20 guides cover it. |

## 23. Revision record

| Revision | Date | HEAD | Note |
|---|---|---|---|
| Phase 7 architecture (initial) | 2026-12-04 | `8542131` | First design: hardening, migration verification, honesty pass, release. Incorporates plan §16/§17/§20/§21/§22. Design only; not approved; not implemented. |
| Phase 7 architecture (consolidated correction) | 2026-12-04 | `e580460` | Scope protection: explicit no-new-feature list (§1) and the "security finding forces one" loophole closed — any forced addition is a separate backlog item requiring separate review + approval (§5/§9). Exit criteria extended with the evidence list (item 9) and the no-smuggled-feature criterion (item 10). M5/B5 recovery and late-reconciliation tests added (§14/§18). Design only; not approved. |
| Phase 7 architecture (R7 correction) | 2026-12-04 | `3a504c0` | §17 migration guide now lists v1→v2 AND v2→v3 upgrades. §20 adds the NB-1 verification conditional: Relay refusal tests re-run while NB-1 is open; worker-dedup tests replace them only if the owner chose option (a). Design only; not approved; committed as `54239a9` and pushed 2026-12-04 (R8 correction). |
| Phase 7 architecture (R8 correction) | 2026-12-05 | `54239a9` | NB-1 DECIDED (option (b)): refusal tests re-run; worker-dedup tests do not replace them. Design only; not approved; committed as `240a3bd`. |
