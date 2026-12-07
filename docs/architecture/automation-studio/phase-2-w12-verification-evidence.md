# W12 Verification evidence (#26, Studio Phase 2)

Date: 2026-12-07. Base: cadeca1. New suites:
`workflow_w12_gate5a_tests` (11), `workflow_w12_gate5b_tests` (13),
`workflow_w12_adversarial_tests` (10).

## Gate 5 A — structural stress: PASS (11/11)
12 nesting (condition + mixed containers) executes, 13 refused;
500-step definition executes (501 refused, steps+compensation
counted); 1,000-iteration loop completes (1,001 refused);
8 parallel branches complete (9 refused); definition size
256 KiB exact accepted / +1 refused; nested combinations
(parallel-in-loop-in-condition, condition-in-loop-in-parallel,
loop-in-loop, wide+deep) complete.

## Gate 5 B — bounded execution stress: PASS (13/13)
Nested containers; loop checkpoint recovery (SIGKILL mid-loop,
resume, no re-execution, attempt=1); parallel failFast true/false
partial results; lease expiry + resume (live lease refused
INSTANCE_LEASED); retry limits exhausted durably; 5,000 cap
breach durable EXECUTED_STEP_LIMIT_EXCEEDED with compensation;
max nesting runtime; side-effect idempotency same logical id.

## Adversarial matrix (Gate 4 §3): PASS after fixes (10/10)
Defects found and fixed in W12 (registered Gate 4 scope):
- workflow.start input was not secret-scanned; secret-shaped
  nested input persisted in state_json. Now scan_json +
  refuse_secret_refs before persistence.
- control.set_variable accepted {"$secretRef": ...} as a
  variable value. Now refused at dispatch
  UNRESOLVED_SECRET_REFERENCE, like condition/loop.
- Depth cap counted set_variable leaf; now containers only.
- Flat-path advance guard errored UNKNOWN hiding instance id;
  now pauses gracefully like the interpreter.
- expression_conformance_v1.json was untracked (clean checkout
  could not compile unit tests); now committed.

## Gate 2/3/4 acceptance mapping
29 rows audited: 8 covered, 14 partial, 7 gap. Remaining gaps
recorded, not silently fixed (need implementation or recorded
supersession): G3 discard marker unimplemented (synchronous
executor), cancel does not mark branch rows cancelled, no
runtime PARALLEL_BRANCH_LIMIT_EXCEEDED for stored definitions,
no worker logical-operation dedup / failed_no_effect taxonomy
(G2 A4/A6 as written), several partials are seeded-evidence
rather than adapter-driven. W7 compensation crash defect and
OD-13 snapshot deferral stand as previously recorded.

## Exit criteria (§3.4)
1 Gate 5 A+B pass. 2 Gate 2/3/4: partial — see gaps above;
cannot honestly claim full pass. 3 Conformance fixture passes
both evaluators and is now committed. 4 No duplicate side
effects after lease expiry/restart: proven Gate 5B. 5 Limits
enforced validation+runtime: proven Gate 5A/B. 6 recover tick:
W6 suite. 7 Compensation: W5 suite. 8 Full regression: parent
clean run. 9 Docs: W11. 10 Version resolution: existing suites.
11 Kill-tests R-1..R-8: covered/partial per mapping.
Phase 2 acceptance remains owner decision on this evidence;
Gate 1 #28 still formally unapproved.
