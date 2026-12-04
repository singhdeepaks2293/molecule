# Phase 5 — Structured Editor

> **Revision header**
> **Date:** 2026-12-04 · **Inspection HEAD:** `8542131` ("Automation Studio Gate 1 Revision 5", pushed)
> **Branch:** `main` · **Schema:** v24 · **Status:** DESIGN AND RESEARCH ONLY — not approved, not implemented.
> **Design-only statement:** nothing in this document authorizes implementation. Phase 5 implementation
> requires Phases 2–4 accepted and a separate explicit implementation authorization from the project owner.
> **Verified vs proposed:** claims about current code were verified against `8542131`. Anything labelled
> **NEW / PROPOSED / DESIGN** does not exist in code today. **CODE TODAY** means verified in `rust/src/` or
> `src/renderer/` at `8542131`.

## 0. Verified baseline (re-verified 2026-12-04)

| Fact | Evidence at `8542131` |
|---|---|
| Renderer workflow pages exist: `Workflows.tsx`, `WorkflowInstances.tsx` — list/detail views consuming `workflow.catalog.get` (Phase 1) and the workflow RPCs via `src/renderer/lib/api.ts` + `src/shared/ipc.ts` + `src/preload/preload.ts` | `git show --stat 229db2f`; `src/renderer/pages/` |
| No structured editor exists: no step-tree editor, no palette, no properties panel, no JSON view, no condition/loop/parallel configurators | `src/renderer/pages/` listing; no editor component exists |
| Catalogue is Rust-owned and fetched via `workflow.catalog.get` (`workflow:read`); the duplicated `step14.ts` SUPPORTED/NEVER lists were removed in Phase 1 after the fetch was verified | Phase 1 commit `229db2f` |
| Definition save/update go through `workflow.definition.create/update` (`workflow:manage`); an update always mints a new version; `keyRenames` rewrites `{{steps.<old>.output}}` references in one Rust-owned operation | `workflow.rs:2537,2613`; `docs/schema/01-json-rpc-methods.md:917-918` |
| Validation is Rust-side: strict step keys `^[A-Za-z][A-Za-z0-9_]{0,63}$` for new definitions, grandfathered existing keys, pinned `actionVersion`, values-inclusive secret scan, 256 KiB / 500-step caps | Phase 1; `rust/src/workflow.rs:535-` |
| Import/export does not exist as a Studio feature; the plan (§13) requires it here; the POC envelope mapping (`notify.send` → `notification.send`, reject `relay.rollback`) is specified, not built | Plan §13; no import/export code in `rust/src/workflow.rs` |
| Preload bridge is restricted; renderer never talks to the engine directly | `src/preload/preload.ts`, `src/shared/ipc.ts` |
| VireoNet's FlowEditor is a reference for UI patterns only (patterns/ideas, no code copying — licensing unresolved, see MEMORY.md 2026-12-04) | Plan D-12; MEMORY.md |

## 1. Purpose and scope

Build the structured (step-card / tree) authoring experience: palette, trigger configuration, step cards,
nested tree, properties panel, drag-and-drop ordering, duplicate/delete, condition builder, loop/parallel
configuration, expression picker, JSON view, validation display, version info, and import/export. The editor
manipulates the same canonical `molecule-flow/1` definition the graph editor (Phase 6) will manipulate;
every structural operation goes through Rust validation.

In scope: all of plan §10.1; import/export (plan §13); the simulation trigger + publish controls' *UI*
(the engine contracts are Phase 4 — this phase wires the buttons to the existing RPCs); optimistic-concurrency
protection against stale writes.

Out of scope: the graph editor itself (Phase 6); schedule/webhook trigger *execution* (Phase 6 — the editor
may configure event/manual triggers here; schedule configuration UI lands with Phase 6); new actions
(Phase 6); approval-policy configuration beyond single-decider + delegation (Phase 3 §22 P3-OD-4).

## 2. Functional requirements

1. **FR-5.1** Action palette built **only** from `workflow.catalog.get` (actions, control steps, trigger types, NEVER list, expression operators). No hardcoded action list in the renderer — a catalogue change (v3 in Phase 6 — CORRECTED, was "v2"; see contract matrix §2) appears in the palette with no renderer change, subject to the pinning rules in FR-5.14.
2. **FR-5.2** Trigger configuration: event trigger (pick from approved event families — ITSM/network/workflow; no invented `device-unreachable` event in v1), manual start; schedule/webhook configuration UI is *disabled with an explanation* until Phase 6 (webhooks excluded from v1 — see §21).
3. **FR-5.3** Step cards + nested step tree: condition branches, loop children, parallel branches render as nested, collapsible trees; depth indicator with the 12-level cap shown; adding a step that would exceed depth/steps caps is refused in the UI *and* by the engine.
4. **FR-5.4** Right-side properties panel: per-step configuration form generated from the catalogue's `inputSchema` (typed fields, required markers, permission hints from `requiredPermissions`); unsupported actions show their `supportNote` and cannot be added as executable steps.
5. **FR-5.5** Drag-and-drop ordering (within a container; cross-container moves allowed only where the tree stays valid), duplicate step (new key, references rewritten by Rust via `keyRenames` semantics), delete step (references to it are refused or rewritten per the engine's rules — the renderer never rewrites references itself).
6. **FR-5.6** Condition builder: visual `all`/`any`/`not` groups + field/op/value rows using the 18 operators (subject to G4-OD-1/OD-3 deferrals); expression picker for `{{ }}` templates with the allowed namespaces (`trigger.*`, `inputs.*`, `vars.*`, `steps.<key>.output`, `item.*`, `run.*`, `error.*`) plus legacy placeholders.
7. **FR-5.7** Loop configuration (list path or count, max iterations display), parallel branch configuration (branch names, `failFast` toggle default `true`, 8-branch cap display).
8. **FR-5.8** JSON view: read-only canonical JSON (pretty-printed) + copy; editing JSON directly is **not** supported in v1 — all edits go through the structured operations so the tree stays valid (see §22 P5-OD-3). The JSON view shows the exact bytes that will be saved (content hash preview).
9. **FR-5.9** Validation: every structural operation triggers Rust validation (save-time validation via `workflow.definition.create/update`); errors are displayed inline on the offending step with the engine's error code and message; secret-scan rejections name the field path only, never the value.
10. **FR-5.10** Version info: current version, catalogue version, `published_version`, publish eligibility (from Phase 4), last simulation result — shown in the editor header.
11. **FR-5.11** Import: paste/upload a definition JSON; the engine validates format, schema version, catalogue compatibility, every action, references, permissions, limits, NEVER-list; valid imports land as **draft, unpublished, disabled**; invalid imports are refused with reasons; imports never execute automatically; POC envelope mapping applies (`notify.send` → `notification.send`; reject `relay.rollback` and unsupported `relay.rollback`); imported metadata is never trusted as authorization.
12. **FR-5.12** Export: download the canonical definition JSON (exact stored bytes) + a human-readable summary; export includes the catalogue version and a `simulated`-style honesty note that the definition is a design artefact, not evidence of execution.
13. **FR-5.13** Stale-write protection: the editor holds the definition version it loaded; saving sends `expectedVersion`; the engine refuses a save whose `expectedVersion` is not the latest (`STALE_DEFINITION_VERSION`) — the editor then reloads and shows a merge/retry prompt, never silently overwriting.
14. **FR-5.14** Catalogue pinning (M2 — consolidated correction pass, 2026-12-04; contract matrix §8.2). The editor uses the catalogue version **pinned by the definition being edited**, never silently the latest: a new definition uses the current catalogue version; an existing definition loads its pinned catalogue version (`workflow.catalog.get` returns the pinned version's rows); the pinned version changes only through the explicit, validated upgrade operation (contract matrix §2 — Rust re-validates every step, reports added/removed/changed actions, refuses incompatible changes, never silently rewrites step parameters, mints a new definition version, and clears `published_version`). If the pinned version is unsupported (unknown to the engine), the editor shows a clear unsupported state (banner + disabled save/publish) and prevents invalid editing or publication. No surface — palette, action selector, properties panel, structured editor, graph editor (Phase 6), import, export, validation — silently exposes new actions to an older definition. The visual graph editor and the structured editor manipulate the same canonical definition through the shared editing-session store.

## 3. Non-functional requirements

- **Responsiveness:** the editor works on definitions up to the 500-step / 256 KiB caps without jank (virtualized step list for large trees; debounced validation display, not debounced saving — saves are explicit).
- **Accessibility:** keyboard-operable tree (arrow-key navigation, Enter to edit), labelled controls, visible focus; drag-and-drop has keyboard equivalents (move up/down buttons).
- **Determinism:** the same sequence of editor operations produces the same canonical JSON (key order, branch order) — the renderer serializes through one function, and the engine is the final authority on canonical form.
- **Offline:** the editor works offline (local-first); catalogue is cached from the last fetch but re-fetched on editor open, and a stale cache is labelled as such.
- **No authority in the renderer:** every rule the editor displays (caps, NEVER list, permissions) is a *display* of engine data; the engine re-checks everything at save.

## 4. Architecture and component responsibilities

| Component | Responsibility in Phase 5 |
|---|---|
| Rust engine | Validation, versioning, `keyRenames` reference rewriting, import validation, stale-version refusal (`expectedVersion`) |
| Electron main | No new responsibility |
| React renderer | The editor itself (NEW pages/components under `src/renderer/pages/` + `src/renderer/components/workflows/`); state management for the editing session; IPC calls through the existing bridge |
| Python SDK | Import/export helpers (thin wrappers over the definition RPCs + local file I/O) |
| SQLite | No schema change in Phase 5 (definitions already versioned) |

## 5. Rust engine responsibilities

- **Save-path validation (existing, extended):** `create_definition`/`update_definition` already validate; Phase 5 adds: `expectedVersion` optimistic-concurrency check on update (refuse with `STALE_DEFINITION_VERSION` when mismatched); import validation entry point (a `workflow.definition.import` RPC or a `mode: import` flag on create — see §22 P5-OD-1) that applies the §2 FR-5.11 rules and forces draft/unpublished/disabled.
- **Reference rewriting:** `rewrite_step_references` remains the single Rust-owned chokepoint (Phase 1); the editor sends `keyRenames` and lets the engine rewrite — the renderer never edits `{{steps.*.output}}` strings itself.
- **Canonical serialization:** the engine returns the canonical JSON for the JSON view; the renderer's JSON view displays engine bytes, never its own re-serialization, so the displayed hash matches the stored hash.
- No new tables, no new permissions, no execution changes in Phase 5.

## 6. Electron main-process responsibilities

- None new. File open/save dialogs for import/export go through Electron's existing dialog APIs via the preload bridge (no direct `fs` access from the renderer).

## 7. React/TypeScript renderer responsibilities

- **New routes/components (PROPOSED structure):** `src/renderer/pages/WorkflowEditor.tsx` (editor shell: header with version/publish info, palette, tree, properties panel, JSON view tabs); `src/renderer/components/workflows/StepTree.tsx` (nested tree, dnd, keyboard nav); `StepCard.tsx`; `PropertiesPanel.tsx` (schema-driven forms from catalogue `inputSchema`); `ConditionBuilder.tsx`; `ExpressionPicker.tsx`; `JsonView.tsx` (read-only); `ImportExportDialog.tsx`; `ValidationPanel.tsx`.
- **State:** one editing-session store (definition + loaded version + dirty flag + validation results); dirty navigation guard (leaving with unsaved changes prompts); every mutation produces a new canonical definition object in memory and marks dirty — nothing is saved implicitly.
- **Catalogue-driven UI:** palette groups by catalogue `category`; forms generated from `inputSchema` (string/number/boolean/enum/object/array); `requiredPermissions` shown as a hint chip ("requires `itsm.cmdb:read`"); `supportNote` shown for unsupported actions; NEVER-list actions never appear in the palette. The palette, action selector, and properties panel all render the **pinned** catalogue version (FR-5.14); an unsupported pinned version shows the unsupported state and disables save/publish.
- **Drag-and-drop:** HTML5 or a small dnd library already in the dependency tree — **no new dependency** in Phase 5 (the only permitted new dependency in the whole programme is `@xyflow/react` in Phase 6, plan §18.1). If the existing tree has no suitable dnd, use up/down buttons + cut/paste semantics instead of adding a dependency.
- **Error display:** engine errors mapped to steps by key; secret-scan rejections show field path only.

## 8. Python SDK responsibilities

- `export_workflow(session_id, definition_id, version?, path)` and `import_workflow(session_id, path)` helpers: read/write local JSON files, call the definition/import RPCs, return the engine's validation result. The SDK validates nothing locally beyond JSON well-formedness; the engine decides.
- No editor logic in the SDK.

## 9. SQLite schema and persistence requirements

- **No migration in Phase 5.** Definitions, versions, catalogue, and simulations already exist. If `expectedVersion` needs a stored field, it is derived from the existing version rows (latest version per definition id) — no new column.
- Import lands as a new definition id (or a new version of an existing id only when the importer explicitly chooses update and passes `expectedVersion` — default is a new draft id to avoid overwriting).

## 10. JSON-RPC API requirements

| Method | Permission | Phase 5 change |
|---|---|---|
| `workflow.definition.create` / `.update` | `workflow:manage` | Update gains optional `expectedVersion` (stale-write refusal); create gains import semantics (see §22 P5-OD-1) |
| `workflow.definition.import` (NEW, or create-flag — P5-OD-1) | `workflow:manage` | Validates + stores as draft/unpublished/disabled; returns validation report |
| `workflow.definition.export` (NEW, convenience) | `workflow:read` | Returns canonical bytes + summary (equivalent to `definition.get` + metadata; a thin wrapper, not a new authority) |
| `workflow.catalog.get`, `workflow.simulate`, `workflow.definition.publish` | As Phases 1/4 | Consumed by the editor UI; no changes |

Error codes: `STALE_DEFINITION_VERSION`, `IMPORT_VALIDATION_FAILED` (with per-issue list), `IMPORT_UNSUPPORTED_ACTION`.

## 11. Event and outbox requirements

- Definition create/update/import/publish events already exist from Phases 1/4; Phase 5 adds no new event types. Import emits the same `molecule.workflow.definition.created` event as a create (with an `imported: true` marker in the payload — a marker, not a new event type).
- No outbox writes from the renderer, ever.

## 12. Authorization, permissions and SoD requirements

- Editing requires `workflow:manage` (same as definition create/update today). Viewing the editor requires `workflow:read`; a read-only user sees the editor in read-only mode (no save, no import, no publish buttons — enforced by the engine on every mutating call, not just hidden in the UI).
- Import requires `workflow:manage` and is subject to the same validation as authoring — importing does not bypass the NEVER list, limits, or secret scan, and imported metadata (e.g. an `author` field claiming Admin) is never trusted as authorization.
- The editor never gains approval or publishing authority beyond the existing RPCs.

## 13. Audit requirements

- Definition creates/updates/imports are audited as today (hash-chained, in-tx); import audit rows record the source (file/paste) and the validation outcome, never the file's secret-shaped content (rejected imports are audited by reason + field path only).
- No new audit mechanisms.

## 14. Failure handling and recovery

- Stale write: refused with `STALE_DEFINITION_VERSION`; the editor reloads the latest version and shows a diff prompt (the user's in-memory edits are preserved in the session so they can re-apply them — the editor never discards user work silently).
- Save failure mid-flight (engine error, crash): the definition version is unchanged (save is one tx); the editor shows the error and keeps the dirty state.
- Import failure: nothing is persisted; the validation report lists every issue (not just the first) so the author can fix in one pass.
- Renderer crash: unsaved edits are lost (no autosave to disk in v1 — see §22 P5-OD-2); saved versions are durable.

## 15. Security boundaries and threat model

- **Malicious import:** the primary Phase 5 threat — a crafted definition file (oversized, deeply nested, secret-bearing, NEVER-list actions, `$secretRef` in variables). All handled by engine validation (§2 FR-5.11 + Gate 4 adversarial matrix); the renderer parses JSON only for display and never executes any part of it.
- **Stale-write overwrite:** a second editor overwriting a newer version — refused by `expectedVersion` (§2 FR-5.13).
- **Renderer as confused deputy:** the editor must not let a `workflow:read` user mutate via a forged RPC — the engine enforces permissions per call; the UI hiding buttons is cosmetic.
- **JSON view as an attack surface:** read-only in v1 precisely so a hand-edited JSON blob cannot bypass the tree invariants (depth, reference integrity) — any future JSON editing needs its own validation design (§22 P5-OD-3).

## 16. Concurrency and performance considerations

- One editor session per definition per user is the supported case; concurrent editors of the same definition are serialized by `expectedVersion` (last writer loses loudly, not silently).
- Large definitions (500 steps): virtualized tree, incremental rendering, no full re-render per keystroke (properties panel edits update the in-memory definition; validation display is debounced).
- Catalogue fetch is cached per editor session; a catalogue version change invalidates the cache (v3 arrives in Phase 6 — CORRECTED, was "v2").

## 17. Backward compatibility and migration strategy

- No migration. Existing definitions open in the editor (legacy schemaVersion 0 definitions open read-only with an "upgrade to canonical" action that re-saves them as schemaVersion 1 through the normal validated path — grandfathered keys are preserved by the engine, not rewritten by the editor).
- The editor never writes a definition the engine would reject; editor version and engine version are independent (the editor is data-driven from the catalogue, so it works against catalogue v1, v2, and v3 — CORRECTED in R7, was "v1 and v2").

## 18. Testing and verification strategy

- Unit (renderer): palette renders only catalogue actions; schema-driven forms generate correct fields; tree operations (move/duplicate/delete) produce the expected in-memory definition; stale-version handling shows the reload prompt.
- Integration: full authoring loop (create → add steps → configure → save → reload → simulate → publish) through the editor against the real engine; import valid/invalid files; export round-trip (export → import → identical canonical bytes); concurrent-edit stale refusal; legacy definition open + upgrade.
- Catalogue-pinning tests (M2): a v1-pinned definition's palette shows only v1 actions (no `cmdb.ci.list` / `itsm.incident.create` before an explicit v3 upgrade); editing a v2-pinned definition uses v2 rows; an explicit upgrade re-validates and clears `published_version`; an unsupported pinned version shows the unsupported state and refuses save/publish; graph and structured editors produce identical canonical JSON for the same mutation.
- NB-1 tests (R7; NB-1 DECIDED option (b), 2026-12-05, R8): the editor must not present Relay loop/retry/parallel idempotency as available — `relay.job.submit` in a loop body, in a parallel branch, or with `maxAttempts` > 1 shows the refusal (`ADAPTER_NOT_RETRYABLE` / `ADAPTER_NOT_RETRYABLE_IN_LOOP` / `ADAPTER_NOT_RETRYABLE_IN_PARALLEL`) under option (b), and the catalogue's `idempotencySupport` declaration for Relay is labelled design-only, not implemented capability.
- Security tests: import of each Gate 4 adversarial case; forged save with `workflow:read` only (refused); oversized/over-nested import refused.
- Regression: full suite vs baseline; clippy/fmt/typecheck clean; renderer build passes.

## 19. Dependencies on earlier phases

| Dependency | Status |
|---|---|
| Phase 1 catalogue + validation + `keyRenames` | Done |
| Phase 2 interpreter + limits + secret rules | Designed; must be implemented + accepted (the editor configures what the interpreter executes) |
| Phase 3 approvals (configuring `wait_approval` steps) | Designed; the editor exposes approver/deadline fields per the Phase 3 contract |
| Phase 4 simulation + publish gate (editor wires the buttons) | Designed; the editor displays eligibility, the engine enforces it |
| Gate 4 expression/secret rules | Designed; the condition builder + expression picker implement them |

## 20. Acceptance criteria

1. Editor uses the Rust catalogue (no hardcoded action lists; proven by a test that changes the catalogue fixture and sees the palette change).
2. Every edit produces a valid canonical definition (save succeeds or the engine error is shown inline; no save produces an invalid stored definition).
3. References remain correct across rename/duplicate/delete/reorder (engine `keyRenames` tests + editor integration tests).
4. Imported workflows remain drafts, unpublished, disabled, and never execute automatically.
5. Stale writes are rejected (`STALE_DEFINITION_VERSION` proven by a two-editor test).
6. Full regression green; docs refreshed (editor guide, plan §20 item 8).
7. Catalogue pinning (M2): the editor respects the definition's pinned catalogue version on every surface; upgrades are explicit and validated; unsupported pinned versions cannot be edited into publication.

## 21. Explicit exclusions and limitations

- No graph editor (Phase 6); no manual JSON editing (see §22 P5-OD-3).
- No schedule/webhook trigger configuration UI (Phase 6); schedule/webhook entries are shown disabled with an explanation until Phase 6, and webhooks are excluded from v1 (approved decision, plan §23.6 Option A).
- No autosave / offline draft persistence in v1 (see §22 P5-OD-2).
- No collaborative simultaneous editing (last-writer-loses-loudly via `expectedVersion`).
- No new renderer dependency in Phase 5.

## 22. Open decisions requiring project-owner approval

| ID | Question | Recommendation | Notes |
|---|---|---|---|
| P5-OD-1 | Import entry point: new `workflow.definition.import` RPC, or a `mode: "import"` flag on `workflow.definition.create`? | New `workflow.definition.import` RPC (explicit, auditable, separately permissioned in future) | A flag is cheaper but hides the import path in audit; a dedicated method makes imports visible. |
| P5-OD-2 | Autosave / draft persistence: save in-progress edits to a local draft (renderer-side or a `draft` definition state)? | No autosave in v1; explicit saves only, with a dirty-navigation guard | A draft state is a new definition lifecycle needing its own design (draft vs versioned rows). v1.1 candidate. |
| P5-OD-3 | JSON view: read-only in v1, or editable with engine re-validation? | Read-only in v1 | Editable JSON is a power-user feature that must re-validate the whole tree; it needs its own design to avoid bypassing tree invariants. |
| P5-OD-4 | Legacy (schemaVersion 0) definitions: read-only + explicit upgrade action (recommended), or auto-upgrade on open? | Read-only + explicit upgrade | Auto-upgrade on open would silently rewrite historical definitions (prohibited — plan §14: never silently rewrite historical definitions). |

## 23. Revision record

| Revision | Date | HEAD | Note |
|---|---|---|---|
| Phase 5 architecture (initial) | 2026-12-04 | `8542131` | First design: structured editor, import/export, stale-write protection. Incorporates plan §10.1/§13, Phase 1 catalogue, Phase 4 publish contracts. Design only; not approved; not implemented. |
| Phase 5 architecture (consolidated correction) | 2026-12-04 | `e580460` | M2: catalogue pinning defined for every editor surface (FR-5.14; palette/properties use the pinned version; explicit validated upgrade only; unsupported pinned version blocks editing/publication). B1: catalogue v3 (not v2) is the Phase 6 version (FR-5.1, §16). Design only; not approved. |
| Phase 5 architecture (R7 correction) | 2026-12-04 | `3a504c0` | §17 now names catalogue v1, v2, and v3 (was v1 and v2). §18 adds NB-1 tests: while NB-1 is open, the editor must not present Relay loop/retry idempotency as available. Design only; not approved; committed as `54239a9` and pushed 2026-12-04 (R8 correction). |
| Phase 5 architecture (R8 correction) | 2026-12-05 | `54239a9` | NB-1 tests updated to the decided option (b): loop + parallel-branch + `maxAttempts` > 1 refusals (`ADAPTER_NOT_RETRYABLE_IN_PARALLEL` added). Design only; not approved; committed as `240a3bd`. |
