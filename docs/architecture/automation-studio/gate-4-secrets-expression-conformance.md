# Gate 4 — Secrets and Expression Conformance

> **Gate 4 — Secrets and Expression Conformance (issue #26)**
> **Date:** 2026-12-04 · **Inspection HEAD:** `8542131` ("Automation Studio Gate 1 Revision 5")
> **Branch:** `main` · **Schema:** v24 · **Status:** DESIGN AND RESEARCH ONLY — not approved, not implemented.
> **Verified vs proposed:** every claim about current code in this document was verified against
> `8542131` before writing (see §0.3). Anything labelled **NEW** / **PROPOSED** / **DESIGN** does
> not exist in code today. Nothing in this document authorizes implementation; Phase 2
> implementation needs its own explicit authorization after Gates 1–4 are approved.

## 0. How to read this document

### 0.1 What Gate 4 is

Gate 4 is the Phase 2 design gate for two things that share one property — they are both about
**what the engine is allowed to know, store, and compute**:

1. **Secrets:** plaintext secret values must never enter persistent workflow state, step
   results, ordinary logs, audit payloads, events, outbox records, simulation output, error
   messages, or renderer-visible responses. References (`{"$secretRef": "<name>"}`) may appear
   in definitions only in the sanctioned shape — and in v1 they are **not a usable capability**:
   the sanctioned shape may be stored (shape-validated at save) but is refused at dispatch with
   `UNRESOLVED_SECRET_REFERENCE`, and no engine or adapter resolution path exists in v1
   (contract 18; §1.2/§1.3 below, corrected). A definition that needs a real secret value in v1
   cannot obtain one through `$secretRef`; any future resolution needs its own design and
   approval.
2. **Expressions:** conditions and dynamic parameters use a restricted, deterministic expression
   language. Its first 9 operators must behave identically to the existing ECA evaluator
   (`events::eval_condition`), proved by a shared conformance fixture — so a condition means
   the same thing in a trigger, a rule, and a workflow step.

Gate 4 depends on Gate 1 (secret-scan foundation from Phase 1, audit boundaries, OD-6) and
applies to Gate 2 (reconciliation verdicts, operator notes, `logical_operation_id` handling)
and Gate 3 (the aggregated parallel output map). It specifies no execution semantics of its
own beyond the evaluator.

### 0.2 Evidence classes

| Class | Meaning |
|---|---|
| **CODE TODAY** | Verified in `rust/src/` at `8542131` |
| **GATE 1 DESIGN** | Specified in the five Gate 1 documents, not yet built |
| **GATE 2 / GATE 3 DESIGN** | Specified in `gate-2-idempotency-reconciliation.md` / `gate-3-parallel-execution.md` |
| **GATE 4 DESIGN** | Specified here, not yet built |

### 0.3 Corrections to the brief

The brief this document implements contained five statements that do not match verified code.
Each is corrected here rather than repeated:

1. **The dispatch-time `$secretRef` refusal does not exist.** Verified: `"$secretRef"` appears
   in production Rust code only in `secret_scan.rs` (`:40` definition, `:202` use in
   `scan_json`); no grep hit for `secretRef` / `SECRET_REF_KEY` exists in `engine.rs`,
   `events.rs`, `handlers.rs`, or in `workflow.rs` outside `secret_scan` and two unit tests.
   `scan_json` explicitly **allows** the sanctioned single-key reference form (`:200-219`), so
   a definition carrying `{"$secretRef": "db-password"}` saves, starts, and passes its params
   through to the action handler **verbatim** — `resolve_value` (`workflow.rs:1523-1603`)
   handles only `$input.<path>` strings and six `{{…}}` placeholders and passes anything else
   through unchanged (`:1520-1522`). The doc comment in `secret_scan.rs:35-40` claims dispatch
   refuses references fail-closed; the claim is **false in code**. This is OD-6 (Gate 1): a
   BLOCKING pre-Phase-2 code fix needing separate authorization. Gate 4 specifies the refusal
   as a design requirement (§1.3); it does not claim it exists.
2. **No `workflow.simulate` exists, and no `[REDACTED]` masking exists anywhere.** Verified:
   no method, RPC handler, or function named `simulate`/`simulation` for workflows exists in
   `rust/src/`; the catalogue states `"Simulation arrives in Phase 4; no action simulates in
   v1"` (`rust/src/migrations.rs:3474-3475`, `:4112`). The only occurrence of `redacted` in Rust
   is an allow-listed event-payload *field name* (`events.rs:601`), not a masking operation.
   The brief's simulation-disclosure test (§3.7) is therefore recorded as a **Phase 4
   requirement specified now, implemented with simulation** — not as a Phase 2 test.
3. **No `workflow::eval_condition` exists.** Trigger conditions are evaluated solely by the
   shared `events::eval_condition` (`workflow.rs:2797`). There is no second implementation to
   disagree with — agreement today is by construction (one function). Gate 4 therefore
   specifies the **creation** of `workflow::eval_condition` and a conformance fixture proving
   it agrees with `events::eval_condition` on the 9 shared operators (§2.4).
4. **No expression size, depth, or regex limits exist.** Verified: no 4,000-char limit, no
   depth-12 limit, and no regex cap anywhere in the workflow/events expression path;
   `eval_condition` / `validate_condition` recurse on `all`/`any`/`not` with **no depth cap**;
   `secret_scan.rs:43` notes "no regex crate in the engine". The limits in §2.3 are new design.
5. **Secret scanning does not cover every persistence boundary today.** `scan_json` is invoked
   at exactly three call sites, all in `workflow.rs` and all at definition-save/dispatch
   validation (`:592` step params; `:736`, `:740` canonical envelope fields). It is **not**
   invoked at output write, snapshot write, or audit write. Audit writes use `scan_text` via
   `validate_audit_content` (`engine.rs:581`, `workflow.rs:453`, `relay.rs:818`) — and all 176
   production `Engine::audit` callers discard the result with `let _ =`, so a rejected audit
   row vanishes silently (the secret is never persisted, which is the security property that
   matters — but the row is lost). Step outputs (`output_ref` detail strings) and instance
   `input` are never scanned. Gate 4 §1.3 specifies the full boundary coverage as design;
   §1.5 records what exists today vs what is new.

### 0.4 Scope

In scope: secret data-flow policy and persistence boundaries, the `$secretRef` contract and
its dispatch-time refusal (OD-6), the expression language (paths, types, 18 operators, limits,
determinism), the conformance fixture, the adversarial test matrix, acceptance criteria.

Out of scope: the maintenance-token transport (OD-21, Gate 1 R5 — approved); the audit
durability fix (OD-19, Gate 1 — in-tx audit); simulation implementation (Phase 4); any new
authentication mechanism or security subsystem (none is introduced here); the Relay worker's
own credential handling (the worker receives credentials in the signed envelope today — an
adapter concern, §1.2).

## 1. Threat model and secret data-flow policy

### 1.1 Goal

Prevent plaintext secret values from entering **any** of: persistent workflow state, step
results, ordinary logs, audit payloads, events, outbox records, simulation output, error
messages, or renderer-visible responses.

**Layered protection (approved decision record §3.3).** No single control carries this goal.
The layers, in order, are: (1) structured input restrictions (definitions may only carry
references, never values — §1.2); (2) secret-reference-only handling, with dispatch-time refusal
as the v1 boundary (contract 18); (3) values-inclusive scanning (§1.3); (4) secret-safe error
handling (§1.4); (5) output/persistence controls (§1.3); (6) dispatch-time validation (§1.3,
OD-6); (7) adversarial tests (§3). **Pattern scanning is one control, not a guarantee that
every possible credential can be detected** (record §3.3; Gate 1 §10). A scanner that misses a
short, unlabelled password is not a design failure — it is the known residual risk of a
high-precision, low-recall scanner, and it is why layers (1) and (2) exist: the system must be
safe even when the scanner misses.

**What the system guarantees, and what it does not (CORRECTED — consolidated correction pass,
2026-12-04).** The system guarantees: (a) structured restrictions prevent plaintext secret values
from being authored into definitions wherever the value matches a known secret shape or a
secret-named key; (b) `$secretRef` values are never resolved inside the engine and any `$secretRef`
reaching dispatch is refused; (c) values matching the scanner's high-precision rules are refused
at every persistence boundary in §1.3; (d) error, audit, and event payloads carry codes and field
paths, never values. The system does **not** guarantee detection of every possible secret: a short,
unlabelled secret passes the scanner; non-string JSON values are never inspected by the string rules
(numbers/booleans/null cannot carry a credential string, but a secret split across values or encoded
to evade the rules is outside what the scanner can see — see §1.6); a secret pasted into free text
that matches no rule passes the scanner. That residual risk must stay qualified in the release notes
(Phase 7 §15) — never described as "secrets cannot leak" without the qualification. The complete
20-path data-flow matrix (definitions, parameters, runtime inputs, trigger payloads, expressions,
conditions, loop variables, adapter requests/responses, step outputs, instance state, simulation,
human-task fields, approval comments and free text, logs, audit, events/outbox, errors, export/import)
is `phase-2-to-final-contract-matrix.md` §7, which is authoritative where the two documents differ.
A field that cannot be classified safely is refused, not admitted on a guess; prohibited content is
always rejected, never redacted.

### 1.2 Secret handling contract

**References only.** Secrets may only be referenced in definitions via the sanctioned form:

```json
{"$secretRef": "<name>"}
```

— exactly one key, `$secretRef`, whose value is a name of 1–128 chars, ASCII alphanumerics plus
`_`, `.`, `-` only (`is_valid_secret_ref_name`, `secret_scan.rs:44`; "no regex crate in the
engine", `:43`). Any other shape is not a reference: an object with `$secretRef` plus any
extra key is refused (the `$secretRef` key itself trips `is_secret_key`, which matches any key
containing `secret` — `events.rs:752-766`); a `$secretRef` whose name is itself secret-shaped
is refused; a `$secretRef` under a secret-named outer key is refused (test,
`workflow.rs:4605`).

**Resolution boundary — v1 status: UNSUPPORTED as a resolution capability (CORRECTED —
consolidated correction pass, 2026-12-04; contract 18).** The previous revision described the
sanctioned reference form as supported (§0.1/§1.2) while §1.3 refused it at dispatch — a direct
contradiction. The resolved position is: the sanctioned shape may be *stored* (shape-validated at
save), but in v1 it is not a usable capability. The workflow engine **never resolves `$secretRef`
to a plaintext value**: it never holds the value in workflow state, never substitutes it into a
condition or a parameter, never logs it, and never returns it. **No adapter resolves `$secretRef`
in v1 either**: there is no adapter resolution path in v1, and an adapter must not treat a
reference object arriving in params as an instruction to fetch a secret — dispatch refuses the
reference before any adapter is reached (§1.3, OD-6), so a reference can never reach a handler.
The "adapter resolves it through its own credential channel" sentence in the previous revision is
withdrawn for v1: adapter-side resolution is a *future* boundary needing its own complete design
(resolution, authorization, lifetime, memory exposure, redaction, adapter boundaries, error handling,
tests) and its own approval. Until such a design is approved, do not describe `$secretRef` as a
usable v1 secret-resolution capability and do not imply a reference can be safely resolved by an
adapter when the engine refuses it.

> **Brief correction.** The brief's parenthetical — "the Relay worker fetching the secret via
> the authenticated pipe" — is imprecise. Today the worker receives credentials inside the
> signed dispatch envelope; there is no worker-side secret-store fetch. The design statement
> is the boundary, not the mechanism: in v1 the boundary is refusal at dispatch; *how* a future
> adapter would obtain a value (envelope credential today; a secret-store fetch in future) is a
> future adapter contract, not a workflow engine behaviour. Until that boundary exists in full
> (OD-6), a definition carrying a reference is refused at dispatch (§1.3).

**Secret references in definitions are never resolved inside state construction, branch
evaluation, or loop materialisation** (Gate 1 §10). A branch condition or a loop item that
contains a `$secretRef` is refused at dispatch with `UNRESOLVED_SECRET_REFERENCE` (§1.3,
§3.6) — it is never evaluated with a substituted value, and never evaluated with the
reference object as data either.

### 1.3 Persistence boundaries and refusal (OD-6)

**The dispatch-time refusal (OD-6, BLOCKING pre-Phase-2 code fix).** Before any action is
dispatched, the engine recursively scans the step's `params`. If any value matches the object
shape `{"$secretRef": "<name>"}`, the dispatch is **immediately refused** with
`error_code: "UNRESOLVED_SECRET_REFERENCE"`. This closes the Phase 1 gap (§0.3 item 1) where
references could leak into action handlers as literal objects. The refusal is implemented as
a one-function check at the dispatch boundary plus tests (Gate 1 OD-6, recommendation A) and
needs **separate authorization** — it is a code change, and it is not part of Gate 4, not part
of Phase 2's gate work, and must land before Phase 2 starts. Until it lands, Phase 2 cannot
start (OD-6 blocks Phase 2).

The dispatch-time scan covers, identically: step `params`; `variables` (loop items, branch
conditions, and `set_variable` values are scanned identically to params — a malicious
imported definition with `$secretRef` in `variables` is refused at dispatch, §3.6); envelope
`inputs`/`outputs`; and compensation-step params. Today only `params` (and, on canonical
saves only, envelope fields) are scanned — the widened coverage is part of the OD-6 fix.

**Redaction: reject, never redact.** The existing `secret_scan::scan_json` and
`validate_audit_content` functions are invoked at **every** persistence boundary:

| Boundary | Scan | On detection |
|---|---|---|
| Definition save | `scan_json` (exists today, `workflow.rs:592,736,740`) | Refuse before persistence (`ValidationFailed`, field path only) |
| Output write (step `output_ref`, branch output, aggregated parallel map) | `scan_json` (**NEW** — no call site exists today) | `OUTPUT_REJECTED`: the node fails, **no value is persisted** (§1.5) |
| Snapshot write (`state_json`) | `scan_json` (**NEW**) | `OUTPUT_REJECTED`: the write is refused; the snapshot is rebuilt from rows (Gate 1) without the value |
| Audit write | `validate_audit_content` (exists; `scan_text` per field) | Row rejected before insert (OD-19: inside the state tx, fail-closed — the transition rolls back) |
| Event / outbox payload | `events::scan_for_secrets` — **keys-only today** (`events.rs:770`, "values are never inspected for content") | **NEW:** values-inclusive scan of workflow event payloads before enqueue; a detected value refuses the enqueue (the transition that would have emitted it fails visibly) |
| Simulation output | Rejection rule specified now, implemented in Phase 4 (§3.7, CORRECTED — consolidated correction pass, 2026-12-04) | A simulation result containing prohibited sensitive data is **rejected** with `OUTPUT_REJECTED`, exactly as a real output (contract 19). No `"[REDACTED]"` masking in v1: masking would imply the value was present and handled, while rejection is the honest control. Simulation must not become an alternate path for exposing protected runtime data. |
| Error messages | Error codes only (§1.4) | A value can never appear because only codes are stored |

**`OUTPUT_REJECTED` semantics.** When a step's output (or a branch's output, or the aggregated
parallel map — Gate 3 §4.4) is secret-shaped, the write is refused and the node fails with
`error_code: "OUTPUT_REJECTED"`. The value is never persisted — not in the node row, not in
the snapshot, not in an audit row, not in an event. The failure is audited with the field path
only. Note the ordering with the length rule (Gate 1 R1: output detail truncated to 4,000
chars before write): **truncate first, then scan** — a 4,000-char string containing a secret
pattern is still refused, not truncated into safety (§4.2).

### 1.4 Error safety

Error *messages* are never copied into state rows; only `error_code` (a controlled enum
string) is stored (Gate 1 §10). Concretely:

- A refused dispatch reports `UNRESOLVED_SECRET_REFERENCE` and the field path — never the
  value, never the reference name's surroundings.
- A refused output reports `OUTPUT_REJECTED` and the field path.
- A refused definition reports `ValidationFailed` with the dotted field path
  (`secret_scan.rs:195-196`: "the suspected VALUE is never included in the error").
- Operator notes (`checkStep`, reconciliation verdicts) are secret-scanned by
  `validate_audit_content` and rejected (never redacted) if secret-shaped — a note that
  pastes a credential is refused, and the operator is told only that the note was refused.
- Every free-text field that accepts workflow data — approval `reason`, `checkStep` note,
  reconciliation verdict note, cancel reason, human-task `instructions` (≤ 4,000 chars) and
  `note` (≤ 500 chars), all ≤ 500 chars except instructions — is scanned the same way at write
  and refused if secret-shaped (contract 20; Phase 3 §5/§9). Human-task text is plain text
  only: it is never evaluated as an expression, template, or command.
- No error path echoes a `$secretRef` *name* together with any value; the name alone is not
  secret, but it is never accompanied by material that could be a value.

### 1.5 What exists today vs what is new (honest ledger)

| Control | Code today | Gate 4 (this document) |
|---|---|---|
| `scan_json` (keys+values, recursive) | Exists (`secret_scan.rs:197`); 3 call sites, definition validation only | Invoked at every persistence boundary (§1.3 table) |
| `value_looks_secret` (5 high-precision rules) | Exists (`:66-96`); detects PEM, JWT, `AKIA…`, credential assignments, ≥40-char mixed-case+digit tokens | Unchanged; limitations documented (§1.6) |
| `validate_audit_content` (length caps + `scan_text`) | Exists (`secret_scan.rs:268`); called by `Engine::audit` — but all 176 production callers discard the result with `let _ =`, so a rejected row vanishes silently | OD-19 (Gate 1) moves audit rows inside the state tx, fail-closed; Gate 4 relies on that, does not re-specify it |
| Dispatch-time `$secretRef` refusal | **Does not exist** (§0.3 item 1) | Specified (§1.3); implemented by the OD-6 fix, separately authorized, before Phase 2. Phase 2 W9 adds the branch-condition and loop-items refusal (same `UNRESOLVED_SECRET_REFERENCE` code, before any evaluation or iteration is persisted) |
| Output / snapshot / event-payload scanning | **Does not exist** | Specified (§1.3). Event-payload scanning implemented in Phase 2 W9 (G4-OD-4: values-inclusive `scan_json` in `events::validate_payload`, inside the domain tx, so refusal rolls back). Output/snapshot scanning (`OUTPUT_REJECTED`) remains unimplemented — not in W9 scope |
| `workflow::eval_condition` | **Does not exist** | Specified (§2); **implemented in Phase 2 W9** (`workflow.rs` `workflow_eval_condition`; 9 shared operators identical to `events::eval_condition` per the conformance fixture, plus the 7 new v1 operators; `matches`/`changed` refused at validation, deferred to v1.1, G4-OD-1/G4-OD-3) |
| Simulation masking | **Does not exist** (no simulation) | Specified now (§3.7); implemented in Phase 4 with simulation |

### 1.6 Scanner limitations (documented residual risk)

`value_looks_secret` is deliberately high-precision and low-recall. Documented gaps
(verified in `secret_scan.rs:66-202`):

- A bare short secret (e.g. a 12-char password with no `password=` assignment) **passes** —
  no rule fires on short unlabelled strings.
- Hex hashes and UUIDs pass by design (all-lowercase, no uppercase — test `:324-326`).
- A standalone 40-char AWS secret key passes except incidentally via the long-token rule.
- Non-string JSON values are never inspected (`scan_json` returns `Ok` for numbers/bools/null,
  `:243`).
- The hyphenated key `api-key` matches **neither** `apikey` nor `_key` in `is_secret_key`, so
  it passes the key rule (only the value rule can catch it).
- A value such as `"real_secret"` under a non-secret key passes: 11 chars, no assignment
  syntax, no long-token shape. The adversarial case in §3.2 is refused **because the
  malformed `$secretRef` form trips the key rule**, not because the leak value is detected —
  the distinction matters, and the test must assert the right reason.

These gaps are acceptable **because** the reference-only rule (§1.2) and the dispatch-time
refusal (§1.3) do not depend on the scanner: a definition cannot carry a plaintext value in
the first place (validation refuses secret-shaped values at save), and a reference cannot leak
into an action handler (dispatch refuses it). The scanner is the backstop, not the wall.
**Do not claim absolute secret detection:** the architecture cannot guarantee it, and this document
must not imply otherwise. A field that cannot be classified safely is refused, not admitted. Nested
objects and arrays are recursed by the scan; numbers, booleans, and null are skipped by the string
rules — a secret encoded to evade string rules is a documented residual risk (contract matrix §7),
not a detected case.

## 2. Expression language specification

A restricted, deterministic expression language is used for conditions (branch decisions,
trigger conditions, loop termination) and dynamic parameter resolution. It is data, not code:
conditions are JSON, evaluated by a pure function, with no access to anything outside the
evaluation context.

### 2.1 Supported syntax and paths

**Paths.** Dotted paths rooted at one of:

| Root | Meaning |
|---|---|
| `trigger.<field>` | Fields of the triggering event envelope |
| `inputs.<field>` | Workflow instance inputs (immutable, Gate 1 `workflow_instance_inputs`) |
| `vars.<field>` | Workflow variables (Gate 1 `workflow_variables`; versioned bindings) |
| `steps.<key>.output` | A completed step's output — see note below |
| `steps.<key>.item` | The current loop item for the step's iteration |
| `run.<field>` | Run metadata: `run.id` (instance id), `run.attempt`, `run.started_at` |
| `error.<field>` | Error context after a failed step — v1: `error.code` (enum string) and `error.step` (step key) only; no free-text message path (§2.5) |

**Path grammar.** Segments are identifiers (`[A-Za-z][A-Za-z0-9_]*`); a node path inside
`steps.<…>` is a dotted node path (`steps.<parent>.branches.<branch>.steps.<key>.output`).
Anything else — empty segments, `..`, `/`, leading digits, non-identifier characters — is an
**invalid path** and resolves to `missing` (§2.2, `missing` operator; §3.4). Paths never
traverse outside the evaluation context: there is no parent reference, no filesystem access,
no attribute access on arbitrary objects.

**Note on `steps.<key>.output`.** Step outputs are **not persisted as structured data in v1**
(verified: the output is a single short detail string in `workflow_steps.output_ref`; the
catalogue states this explicitly). In v1, `steps.<key>.output` therefore resolves to the
output **detail string** (or `Null` if the step has not completed / has no output). Structured
output access (fields inside a JSON output) is a future extension, gated on structured output
persistence — it is not specified here and must not be assumed by definition authors.

**Types.** String, Number, Boolean, Null, Array of Strings/Numbers. Objects are not a value
type in expressions (a path resolving to an object is treated as `missing` for comparison
purposes, except for `exists`).

**Missing paths.** Resolve to `Null`. Using `Null` in a comparison follows standard SQL
three-valued logic: `Null == "x"` is False, `Null != "x"` is False, `Null < 1` is False —
any comparison involving `Null` (other than the `missing` / `exists` operators, which are
defined on it) is False. The `missing` operator is the way to test for it. (Conformance note:
for the 9 shared operators, `events::eval_condition`'s observable behaviour — as pinned by
the fixture, §2.4 — is authoritative; see G4-OD-2.)

**W9 finding (2026-12-06, Phase 2 W9, issue #26) — the §2.1 sentence above is amended
on exactly one case.** The reference implementation diverges from the three-valued-logic
sentence: `Null != "x"` evaluates **True** in `events::eval_condition` (`!=` is the
negation of JSON equality, and Null is not equal to `"x"`). The conformance fixture pins
True (case `ne-null-vs-string`, `rust/fixtures/expression_conformance_v1.json`), and
`workflow::eval_condition` matches it identically on the 9 shared operators. Per G4-OD-2
the fixture is authoritative for the 9; the sentence above stands for the other
comparisons, which the fixture confirms (`Null == "x"` False, `Null < 1` False,
`Null <= 1` False, `Null > 1` False, `Null >= 1` False).

### 2.2 Operators (18 total)

| # | Operator | Meaning | v1 status |
|---|---|---|---|
| 1 | `==` | Equal | **Shared (1 of 9)** — must match `events::eval_condition` exactly |
| 2 | `!=` | Not equal | **Shared (2 of 9)** |
| 3 | `<` | Less than | **Shared (3 of 9)** |
| 4 | `<=` | Less than or equal | **Shared (4 of 9)** |
| 5 | `>` | Greater than | **Shared (5 of 9)** |
| 6 | `>=` | Greater than or equal | **Shared (6 of 9)** |
| 7 | `in` | Array membership (value ∈ array) | **Shared (7 of 9)** |
| 8 | `contains` | String substring, or array item membership | **Shared (8 of 9)** |
| 9 | `exists` | Key/path exists and is not Null | **Shared (9 of 9)** |
| 10 | `not_in` | Negated array membership | **Implemented in Phase 2 W9** (workflow evaluator) |
| 11 | `missing` | Path resolves to Null or does not exist | **Implemented in Phase 2 W9** |
| 12 | `is_empty` | String length 0, or array length 0 | **Implemented in Phase 2 W9** |
| 13 | `is_true` | Strict boolean `true` | **Implemented in Phase 2 W9** |
| 14 | `is_false` | Strict boolean `false` | **Implemented in Phase 2 W9** |
| 15 | `changed` | Compares current value to a stored previous value | **v1.1 (deferred)** — needs a stored previous value; in v1 the operator exists in the catalogue as `supported: false` and is refused at validation |
| 16 | `starts_with` | String prefix | **Implemented in Phase 2 W9** |
| 17 | `ends_with` | String suffix | **Implemented in Phase 2 W9** |
| 18 | `matches` | Regex, capped at 500 characters, no backtracking exploits | **v1.1 (deferred, G4-OD-1)** — no regex crate in the engine; in v1 the operator exists in the catalogue as `supported: false` and is refused at validation |

The first 9 must behave **identically** to the existing `events::eval_condition` to ensure
conformance between ECA rules and workflow conditions. Verified: `events::eval_condition`
(`events.rs:2051-2110`) implements exactly those 9 in its `match op` (`:2076-2107`), plus the
structural combinators `all` / `any` / `not` (`:2055-2064`); unknown op → `false` (`:2107`);
non-object condition or missing `field`/`op` → `false` (`:2052`, `:2065-2072`). The validator
`validate_condition` (`events.rs:1939-2010`) allow-lists the identical 9 (`:2003-2009`). The
catalogue v1 seed holds exactly 9 `expressionOperators` (`migrations.rs:4006-4069`, test `:5902`
asserts length 9). The other 9 are the Phase 2 W9 work: the 7 new v1 operators are
implemented in `workflow::eval_condition` (and listed supported in catalogue v3, migration
v28); `matches` and `changed` return `false` at eval (fail-closed backstop) and are refused
at validation, deferred to v1.1 (G4-OD-1/G4-OD-3).

**Combinators.** `all` / `any` / `not` are structural (a condition object may combine
sub-conditions with them), with the same semantics as `events::eval_condition`. They are not
counted among the 18 operators.

### 2.3 Evaluation limits

| Limit | Value | Enforcement |
|---|---|---|
| Max expression size | 4,000 characters (serialized condition JSON) | Refused at definition validation with `EXPRESSION_TOO_LARGE` (§3.5) |
| Max nesting depth | 12 levels (condition nesting via `all`/`any`/`not`) | Refused at definition validation with `EXPRESSION_TOO_DEEP`; runtime re-check (defence in depth) |
| Regex (`matches`) | Pattern ≤500 characters; no backtracking exploits (see G4-OD-1) | Refused at validation with `EXPRESSION_TOO_LARGE` / `INVALID_REGEX` |
| Determinism | **No access to clock, random number generators, or external I/O.** Identical inputs must always produce identical outputs | By construction: the evaluator takes only (condition, context) and returns a boolean; the fixture (§2.4) runs each case twice and asserts identical results |

The depth cap (12) matches the Gate 1 nesting-depth cap — one number, one meaning, enforced
in the same validation tree walk. The 4,000-char cap is new (no 4,000-char limit exists in the
expression path today — §0.3 item 4); it is deliberately the same number as the output-detail
cap so that "4,000 chars" means one thing across the workflow engine.

### 2.4 Conformance fixture (the proof the two evaluators agree)

A **conformance fixture** is the deliverable that proves `events::eval_condition` and the new
`workflow::eval_condition` agree on all 9 shared operators. It is a data file (JSON) plus a
test harness, run in CI:

- **Fixture cases.** For each of the 9 shared operators: true-case, false-case, null/missing
  input case, type-mismatch case (e.g. string compared to number), empty-string case, empty
  array case, and boundary cases for the ordering operators (equal values for `<`/`<=`/`>`/
  `>=`). Each case records: the condition JSON, the context JSON, and the expected boolean
  **as produced by `events::eval_condition`** (the reference implementation — the fixture is
  generated against it, not hand-written to an ideal).
- **Harness.** Runs every fixture case through both evaluators and asserts identical results.
  Any disagreement fails CI. The harness also runs every case twice through
  `workflow::eval_condition` and asserts identical results (determinism, §2.3).
- **Scope.** The fixture covers the 9 shared operators and the `all`/`any`/`not` combinators.
  The 7 new v1 operators (`not_in`, `missing`, `is_empty`, `is_true`, `is_false`,
  `starts_with`, `ends_with`) have their own fixture cases asserting specified
  behaviour (not agreement — there is nothing to agree with). `matches` and `changed`
  have no agreement cases: they are in the fixture's `unsupported` section, which asserts
  validation refuses them (deferred to v1.1, G4-OD-1/G4-OD-3). The fixture as delivered
  in Phase 2 W9 is `rust/fixtures/expression_conformance_v1.json` (125 cases: 79 shared,
  6 divergences, 38 workflow-only, 2 unsupported), with the harness in
  `workflow.rs` (`w9_expression_conformance_fixture`).
- **Null semantics.** Where the specified three-valued logic (§2.1) and
  `events::eval_condition`'s observable behaviour differ, the fixture records the difference
  as a finding (G4-OD-2): the fixture is authoritative for the 9, and the specification is
  amended to match it — the specification does not silently overrule the reference
  implementation.

### 2.5 `error.<field>` restriction

The `error` root exposes only `error.code` (a controlled enum string, e.g.
`PARALLEL_BRANCH_FAILED`, `OUTPUT_REJECTED`, `UNRESOLVED_SECRET_REFERENCE`) and `error.step`
(the step key). There is **no** `error.message` path in v1: free-text error messages are never
copied into state rows (Gate 1 §10) and must never become condition inputs, because a message
could carry a value that a condition then branches on — and branch decisions are persisted
(paths + hash, never values, Gate 1 OD-7). If a future version adds a message path, it must
pass through the same secret scan as any other persisted value, and the addition needs its own
design decision.

## 3. Adversarial test matrix

The following test scenarios must be implemented in `rust/src/secret_scan.rs` and
`rust/src/workflow.rs` tests. Each names the input, the expected behaviour, and — where the
brief's stated reason was imprecise — the actual mechanism.

### 3.1 Secret value under a misleading key name

**Input:** a definition param `{"hostname": "AKIAIOSFODNN7EXAMPLE"}`.
**Expected:** refused by `value_looks_secret` at dispatch (rule 3: `AKIA` + 16 alphanumerics,
`secret_scan.rs:115`). The key name is irrelevant — the scan is values-inclusive. The
refusal names the field path only.

### 3.2 Nested secrets

**Input:** `{"config": {"auth": {"$secretRef": "x", "leak": "real_secret"}}}`.
**Expected:** refused. **Mechanism (corrected):** the refusal comes from the malformed
reference form — the object has `$secretRef` plus an extra key, so the `$secretRef` key trips
`is_secret_key` — **not** from detection of the `"real_secret"` value, which on its own would
pass `value_looks_secret` (11 chars, no assignment syntax, no long-token shape; §1.6). The
test must assert refusal *and* assert the reason is the malformed reference, so a future
scanner change does not silently change what the test proves. The outer object is not the
sanctioned single-key form, and no nested object may smuggle an extra key past the scan.

### 3.3 Secret leakage through error messages

**Input:** any refused definition, output, or dispatch from §3.1/§3.2/§3.5/§3.6.
**Expected:** the error carries **codes only** (`UNRESOLVED_SECRET_REFERENCE`,
`OUTPUT_REJECTED`, `ValidationFailed` + field path). No value is echoed — not in the error,
not in the audit row, not in the event. The test asserts the absence of the secret string
from the error, the audit table, and the outbox.

### 3.4 Expression path traversal

**Input:** a condition path such as `steps.../../../etc/passwd`, `steps..foo`, `steps.`
(empty segment), `steps.9lives.output` (leading digit).
**Expected:** the path parser restricts segments to valid identifiers
(`[A-Za-z][A-Za-z0-9_]*`); an invalid path resolves to `missing` (and the `missing` operator
returns true for it; any comparison on it is False per three-valued logic). No traversal
outside the evaluation context is possible — there is no parent reference and no filesystem
access in the evaluator. The test asserts each malformed path resolves to `missing` and that
no panic or error escapes the evaluator (invalid input → `missing`, never a crash).

### 3.5 Oversized expression

**Input:** a condition whose serialized JSON exceeds 4,000 characters.
**Expected:** refused at definition validation with `EXPRESSION_TOO_LARGE`. The definition
is not saved. (A condition at exactly 4,000 characters passes; 4,001 fails — the test asserts
both sides of the boundary.)

### 3.6 Malicious imported definition with `$secretRef` in variables

**Input:** an imported definition carrying `{"$secretRef": "db_password"}` inside `variables`
(or inside a loop item, or inside a branch condition).
**Expected:** refused at dispatch with `UNRESOLVED_SECRET_REFERENCE`. Variables are scanned
identically to params — the dispatch-time scan covers `params`, `variables`, loop items, and
branch conditions (§1.3). The test also asserts the refusal happens **at dispatch** (not
only at save): a legacy-saved definition (saved before the widened scan) carrying the
reference must still be refused when it is dispatched, because dispatch-time validation of
historical definitions applies the secret scan (Gate 1: legacy definitions remain readable
but must pass current dispatch-time checks before execution — record §3.5).

### 3.7 Simulation disclosure (CORRECTED — consolidated correction pass, 2026-12-04)

**Input:** a simulated run of a definition containing `$secretRef` fields, or a simulation whose
stub output contains prohibited sensitive data.
**Expected:** the simulation result is **rejected** with `OUTPUT_REJECTED` (safe error: code + field
path only), exactly as a real output is rejected — never masked. The previous revision's
`"[REDACTED]"` masking rule is withdrawn: masking is inconsistent with the reject-not-redact rule
used at every other boundary (§1.3), and it would let simulation become an alternate path for
handling protected data. The consistent terminology is `OUTPUT_REJECTED` in Gate 4 and Phase 4.
**Status: Phase 4 requirement, specified now.** No `workflow.simulate` exists today (§0.3 item 2),
so this test cannot run in Phase 2; it is specified here so the simulation design (Phase 4) inherits
the rejection rule rather than inventing its own. Simulated outputs are scanned by `scan_json` before
rendering, exactly as real outputs are scanned before persistence; a detected value refuses the
simulation result, and the reference *name* is never shown alongside any value.

## 4. Acceptance criteria

### 4.1 A1 — Conformance fixture passes

The conformance fixture CI test passes, proving `events::eval_condition` and the new
`workflow::eval_condition` agree on **all 9 shared operators** (plus the `all`/`any`/`not`
combinators), across true/false/null/type-mismatch/empty/boundary cases (§2.4). A single
disagreement fails CI.

### 4.2 A2 — Secret-shaped output is blocked, not persisted

A unit test proves that if an action attempts to return a 4,000-char string containing a
simulated secret pattern, the write is **blocked**, the node fails with `OUTPUT_REJECTED`,
and the secret is **not present in the database** — asserted by querying the node row, the
instance snapshot, the audit table, and the outbox for the secret string and finding it in
none of them. (Note the ordering: truncate to 4,000 chars first, then scan — §1.3. The test
input is exactly 4,000 chars so truncation cannot be the reason it passes.)

### 4.3 A3 — `$secretRef` in a loop item or branch condition is refused at dispatch

A definition containing `{"$secretRef": "db_password"}` in a loop item **or** in a branch
condition is refused at dispatch with `UNRESOLVED_SECRET_REFERENCE`. The test covers both
placements and asserts the refusal happens at dispatch (not only at save) by dispatching a
legacy-saved definition carrying the reference.

### 4.4 A4 — No value leaks through errors

For each refusal in §3, the test asserts the secret string appears nowhere in the error
response, the audit table, the event/outbox tables, or the renderer-visible definition JSON.
(This is the executable form of §3.3.)

### 4.5 A5 — Invalid paths never panic

For each malformed path in §3.4, the evaluator returns `missing` (no panic, no error, no
exception escaping into the engine). The test fuzzes path shapes beyond the listed examples
(empty string, lone dots, 200-char segments, unicode) and asserts the same.

## 5. Open decisions

### G4-OD-1 — `matches`: how is regex implemented without a regex crate? — RECOMMENDATION A (defer `matches` to v1.1)

- **A (recommended):** `matches` is specified now but ships as `supported: false` in catalogue
  v2; it is refused at validation until a regex implementation is chosen. Rationale: the
  engine has no regex crate (`secret_scan.rs:43`), and the approved decision record §9.8
  forbids new Rust crates in Phase 1 scope — a hand-rolled regex engine is a security risk
  (backtracking exploits are exactly what the 500-char cap is meant to bound, and a
  hand-rolled engine is where such exploits are introduced). The conformance fixture then
  covers 17 operators in v1.
- **B:** implement a restricted NFA-based matcher for a documented subset (literals,
  `.`, `*`, `+`, `?`, character classes, anchors — no backreferences, no lookaround). Rationale:
  no new dependency. Rejected for v1: a hand-written matcher is new attack surface in the
  component that guards secret handling, and its subset would need its own conformance
  fixture.
- **C:** approve a regex crate (e.g. the `regex` crate, no-backtracking by construction) as a
  Phase 2 dependency. Rationale: the standard solution. Rejected for *this gate* to decide:
  a new dependency needs its own approval (licence, audit, supply chain) and is outside a
  design gate's authority to grant.
- **Blocks Phase 2** if undecided: determines whether `matches` is validated or refused in v1.

### G4-OD-2 — Null semantics: specification or reference implementation? — RECOMMENDATION A (fixture is authoritative for the 9; specification amended to match)

- **A (recommended):** for the 9 shared operators, `events::eval_condition`'s observable
  behaviour as pinned by the fixture is authoritative; where the §2.1 three-valued-logic
  statement differs, the fixture finding amends the specification. Rationale: the point of
  conformance is that the two evaluators agree; the reference implementation is the only
  existing ground truth.
- **B:** the specification's three-valued logic is authoritative and `events::eval_condition`
  is changed to match. Rejected for v1: it changes ECA rule behaviour for existing rules, a
  wider blast radius than a workflow gate should carry.
- **Does not block Phase 2** (the fixture records findings either way); the owner confirms the
  direction before the fixture is written.
- **Resolved in Phase 2 W9 (2026-12-06):** the fixture found exactly one divergence from
  the §2.1 three-valued-logic sentence — `Null != "x"` is **True** in the reference
  (case `ne-null-vs-string`); the fixture pins True, the workflow evaluator agrees, and
  §2.1 is amended to match. No other Null comparison diverges.

### G4-OD-3 — `changed`: what is the "stored previous value"? — DEFERRED to v1.1 (no decision needed now)

- `changed` compares the current value to a stored previous value. No such stored value exists
  in v1 (no per-path history in `workflow_variables` or node rows). The operator is specified
  in the table (§2.2) and refused at validation in v1 (`supported: false`). Its storage design
  belongs to the v1.1 work that introduces it. Recorded here so the deferral is explicit, not
  an oversight.

### G4-OD-4 — Event-payload scanning: values-inclusive scan before enqueue, or keep keys-only? — RECOMMENDATION A (values-inclusive, as specified in §1.3)

- **A (recommended):** workflow event payloads are values-inclusive scanned before outbox
  enqueue; a detected value refuses the enqueue and fails the emitting transition visibly.
  Rationale: a secret in an event payload reaches the outbox, Kafka, and every subscriber —
  the widest blast radius of any boundary.
- **B:** keep `events::scan_for_secrets` keys-only for events. Rejected: it leaves the widest
  exfiltration path unscanned.
- **Blocks Phase 2** if undecided: determines the outbox enqueue path.

## 6. Dependencies and consistency with Gates 1–3

| Item | Gate 4 use |
|---|---|
| Phase 1 `secret_scan.rs` (`scan_json`, `value_looks_secret`, `validate_audit_content`) | The scanning primitives; Gate 4 extends their *invocation* to every boundary, it does not replace them |
| OD-6 (`$secretRef` dispatch-time refusal) | Specified here (§1.3); implemented as a separate pre-Phase-2 fix; blocks Phase 2 |
| OD-19 (audit in-tx, fail-closed) | Relied on for audit-boundary enforcement (§1.3, §1.5); not re-specified |
| Gate 1 §10 (secret handling: never resolved in state/branch/loop; error codes only; OUTPUT_REJECTED) | Adopted unchanged; Gate 4 adds the boundary table, the widened dispatch scan, and the evaluator |
| Gate 1 caps (output detail 4,000 chars; definition 256 KiB; depth 12) | Output cap: truncate-then-scan (§1.3); expression cap 4,000 chars chosen to match (§2.3); depth cap 12 shared with nesting (§2.3) |
| Gate 2 reconciliation verdicts + operator notes | Notes are secret-scanned by `validate_audit_content` (§1.4); verdicts carry error codes and output refs, never free-text values |
| Gate 2 `logical_operation_id` | An id, not a secret; it may appear in audit rows, events, and operator displays. It must never be confused with a credential: the scanner's long-token rule (≥40 chars, mixed case + digit) must not false-positive on UUIDs — verified: UUIDs are hex with hyphens, all-lowercase, no uppercase, so rule 5 does not fire (test `secret_scan.rs:324-326`) |
| Gate 3 aggregated parallel map | Scanned as a single JSON value before persistence (§1.3; Gate 3 §4.4) |
| Gate 3 branch decisions | Branch decisions persist paths + hash, never values (Gate 1 OD-7); conditions evaluated by this gate's evaluator (§2) |
| OD-20 (waiting compensation prohibited) | Untouched: no expression evaluation happens in compensation beyond the refusal rules; a `$secretRef` in a compensation step is refused at dispatch like any other |
| Simulation (Phase 4) | Masking rule specified now (§3.7); implementation deferred with simulation |

## 7. Revision record

| Revision | Date | Inspection HEAD | Change |
|---|---|---|---|
| Gate 4 (initial) | 2026-12-04 | `8542131` | First design: secret data-flow policy and persistence boundaries, `$secretRef` contract and OD-6 dispatch-time refusal, 18-operator expression language with conformance fixture, adversarial test matrix, acceptance criteria A1–A5, open decisions G4-OD-1–G4-OD-4. Brief corrections recorded in §0.3 (no dispatch-time refusal exists; no simulation or masking exists; no `workflow::eval_condition` exists; no expression limits exist; scanning covers only three call sites today). |
| Gate 4 (consolidated correction) | 2026-12-04 | `e580460` | B6: one truthful secret-data policy — scanner is one control, never the primary boundary; honest guarantee/non-guarantee stated (§1.1); `$secretRef` resolved to one v1 status: UNSUPPORTED as a resolution capability, stored shape-validated but refused at dispatch, no adapter resolution in v1 (§0.1/§1.2); simulation rejection replaces `"[REDACTED]"` masking (§1.3/§3.7, terminology `OUTPUT_REJECTED` everywhere); free-text/human-task fields brought under the same policy (§1.4); unclassifiable fields refused (§1.6). Authoritative 20-path data-flow matrix: contract matrix §7. Design only; not approved. |

**Status: GATE 4 READY FOR ARCHITECTURE REVIEW** (pending the parent verification and the
project owner's review; ready for review ≠ approved). Corrected in the consolidated correction pass
(2026-12-04, HEAD `e580460`); the corrections above are part of the review, not a new approval.
