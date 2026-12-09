# Molecule — current status (2026-12-09)

Living snapshot. Honest labels: *done* = built + parent-verified;
*unproven* = not yet observed live. Architecture page (artifact
`molecule-architecture`, tracker #25) mirrors this file.

## Done

- **Automation Studio Phase 2 (#26):** W1–W12, Gate 5 A+B passed
  (parent 591/0). Caps: 5,000 executed steps/instance; OD-13 payload
  caps. Deferred honestly: OD-13 snapshot assert, W7 defect,
  Gate 2/3/4 partial (8 covered / 14 partial / 7 gap).
- **Studio + whole-UI rebuild:** top-level Automation Studio nav
  (Builder / Approvals / Runs, not under ITSM), palette/canvas/
  inspector, nested condition/loop/parallel authoring, schema-driven
  inspector, honest local simulation, approvals/runs, Ctrl/Cmd+K,
  dark/light, density, live update log pane. Design contract:
  `docs/ui-design-contract.md`. Visual-audit fixes (chevron, bare-input
  theming, topbar, table scroll, log pane, login/Studio mobile)
  screenshot-verified, UI tests 12/12 — **live in `d182c25`**;
  separate Automation Studio nav verified live 2026-12-08.
  Gaps: `control.wait_approval` not authorable, no `save_as`,
  simulation does not execute catalogue actions.
- **Gate 1 (#28):** approved by Muse + Qwen + ChatGPT, closed.
  Linux-only; Windows transport is contract/documentation only.
- **Vault Phase 1 (#36):** plan v0.22 sign-off; migration v29,
  envelope encryption, bindings/RBAC (`vault:admin`/`vault:use`),
  rotation/revocation, audit allocator/fence/replay, workflow
  `$secretRef` dispatch-only (never definitions/logs/UI; refused in
  branch/loop), 28 `vault.*` methods, parent 541/0. Lightweight
  module, not a full-scale vault product. **Phase 2 gated** on
  target-host runbook + restore drill; no real credentials yet.
- **Verification loop (#1 + #22):** `checks.verify.run`, compare
  tests, soak, final vs immediate verdict, halt →
  `verification-failed`, rollback offer/authorization, workflow
  precheck/verify actions, migration v30, catalogue v4, parent
  610/0. **Not closed:** no Relay restore capability (rollback
  execution refuses `restore-capability-unavailable`), live FortiOS
  post-check unrun.
- **Per-tab GUI redesign (#38–#77):** complete, ChatGPT UI/UX AGREE
  (final P0s fixed), promoted live `32d71e1`, schema v33, gate
  cleared, tailErrors empty, Admin verified 2026-12-09; issues closed.
  Inventory #30 included (migration v31); SLA v32; approvals v33.
- **Counts:** schema v33 deployed (v34 Script #31 in source, awaiting
  GUI promotion) · 479 methods · 439 event types ·
  564 catalogue entries · 21 topics · 60 permissions.
- **Script (#31):** versioned definitions, immutable published
  versions, frozen deny-by-default inventory projection, Python
  only inside a Linux namespace sandbox (fail-closed, never
  unsandboxed), `$secretRef` refused, propose-only validated
  output, workflow `qapp.run` (catalogue v6; simulation never
  executes), Scripts tab. Contract: `docs/schema/07-scripts.md`.

## #35 Docker self-update — GUI promotion proven, drills owed

**GUI promotion proven live 2026-12-08:** Update-button promotion
`7b384d2` → `d182c25`, and latest promotion to `32d71e1`
(schema v33) on the operator server; final-steady-state ok, gate
cleared, tailErrors empty, Admin sign-in verified.
Update log pane showed 23 lines through promotion in the live
session. **Gap:** log pane does not persist after refresh/sign-in.
#37 (promotion test issue) closed on this proof.

Still owed before #35 can close: rollback drill, adoption verify
incl. fake-listener proof, bundle passphrase into the temporary
vault + shred adoption log, log-pane persistence fix.

## Backlog plans (drafted, not agreed/built)

- #30 inventory: built and live (schema v31, in `32d71e1`).
  #31 Script v1, #32 custom fields, #34 public API: plans drafted
  outside the repo; three-reviewer rounds in order #31 → #32 → #34.
- #33 CMDB adapter: spec v0.10 signed off; implementation gated on
  Stages 1–3 + C-4 allowlist. NetBox has no ETag/If-Match
  (correction owed to reviewers); engine reaches neither NetBox nor
  ServiceNow today (transport decision OPEN-7-1 first).
- Decisions #2/#5/#6/#7: **unanimous** Muse + ChatGPT + Qwen 4 Max,
  recorded on the issues 2026-12-08 (#2 comment 7499320848, #5
  7499321138, #6 7499321435, #7 7499321719):
  - #2 checks: fail-closed always incl. parse failure (C-1/C-6);
    per-template `wait_up_to` default 300s, 30–600s (C-2);
    test-before-publish mandatory block/halt (C-3); operator authors,
    Admin publishes (C-4); device override self-publish, group/global
    Admin (C-5); Type 5 banned, 6/9 only (C-7); per-check timeout
    provisional 30–60s default inside existing 180s device cap, no
    5-minute pack raise (C-8).
  - #5 Laya: pinned deps approved for evaluation prototype only;
    production wiring needs separate approval after held-out eval.
  - #6 search Model B: OpenSearch 3.10.1 (Apache 2.0), not ES/ELv2;
    optional, FTS5 fallback, live validation still owed.
  - #7 Kafka: rdkafka 0.39.0 approved, optional feature,
    default-features off, ThreadedProducer, disabled by default,
    outbox remains source of truth.
- Remaining open: #3, #4, #8–#10, #18–#20, #23, #24, #25 (tracker,
  stays open), #27, #29 epic. Re-check live issue state before acting.

## Gates / owner decisions

Studio Phase 2 acceptance · vault Phase 2 runbook/restore ·
#35 operator-present drills · NetBox seeding · live FortiOS verify.
