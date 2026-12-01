# Molecule — Step 13 Hardening Record

**Date:** 2026-12-01 · **Scope:** the whole Molecule build (Phases A–D +
ITSM Steps 2–12), hardened per master spec §20 Step 13, plus the packaging
evaluation (D-22, separate note:
`MOLECULE_ITSM_PACKAGING_EVALUATION.md`).

**Method:** each item below was confirmed against the source before any
claim was made; every fix landed with a regression test that fails on the
Step 12 tree and passes on the Step 13 tree (or a stated reason why that
was not possible). Evidence is the Step 13 test suite
(`rust/tests/itsm_step13_tests.rs`, 12 tests), the verify driver
(`scripts/step13-verify.mjs`, 95 checks), and the full final sweep
(§8). Nothing in this note claims a check that did not run.

## 1. What was hardened and fixed

### H1 — Engine log rotation (D-20) — DONE

- **Gap:** the engine's stderr was drained to `<userData>/logs/engine.log`
  with no rotation (OBS-1): unbounded growth on a long-running install.
- **Fix:** new `src/main/log-rotation.ts` (`RotatingLog`, no Electron
  dependency): rotate at **10 MiB, keep 5 files** (`engine.log.1`…`.5`),
  exactly the D-20 numbers. `src/main/bridge.ts` drains stderr through
  it. Rotation never touches the audit chain (audit lives in SQLite).
  A write/rotate failure marks the log failed and carries on — logging
  never breaks the engine.
- **Evidence:** `scripts/log-rotation-test.mjs`, 13/13 checks
  (accumulation, rotation, keep/drop, content preservation, bounded
  bytes, unwritable-dir failure without throwing, D-20 defaults);
  run inline by `scripts/step13-verify.mjs`.

### H2 — DEK handling: fail-closed on corrupt key (D-17) — DONE; rotation still deferred

- **Gap (found in source):** `load_dek` in `rust/src/engine.rs`
  **silently minted a fresh key** when stored key material was
  unreadable or corrupt. A fresh key means every secret encrypted
  under the old key becomes undecryptable — silent, catastrophic,
  data-loss-by-default.
- **Fix:** fail-closed. A corrupt keyring value or a corrupt /
  unreadable `dek.key` aborts startup with a clear error
  ("Refusing to mint a replacement key…"). A fresh key is minted
  ONLY when no key material exists anywhere. A valid key file with
  drifted permissions is repaired to 0600 and reported in the health
  detail string. The `Crypto` error display was fixed so the message
  is no longer dropped from the startup error (`"crypto error: {0}"`).
- **Rotation stays deferred (D-17, user decision 2026-12-01):**
  "Deferred — no DEK rotation in ITSM scope, recorded as a known
  limitation… If ever wanted: dedicated design + user approval; never
  folded silently into a step." Step 13 does not implement rotation:
  it is a high-risk migration (re-encrypt every secret; a bug loses
  all secrets) and needs its own design. The known limitation stands:
  long-lived DEKs, no rotation or escrow; recovery from a corrupt key
  is restoring `dek.key`/the keyring entry from backup, or accepting
  loss of encrypted secrets.
- **Evidence:** Rust tests `corrupt_dek_key_file_fails_startup_without_rekeying`
  (file left untouched, stderr names the refusal) and
  `dek_key_file_permissions_repaired_to_0600`; verify driver DEK
  section (fixture engine starts, corrupt key → exit 1, file
  untouched, error names the refusal).

### H3 — Last-admin Admin-role removal guard (A-D1-adjacent) — DONE

- **Gap (confirmed in source):** `users.update` guarded only status
  changes (A-D1). Removing the Admin *role* from the last admin via
  `users.update` was unguarded — a one-call way to brick the instance
  (no admin left to manage users).
- **Fix:** `users_update` now refuses removing the Admin role from
  the last active admin; `ensure_not_last_active_admin` was
  refactored to take an action string (`"suspend or disable"` /
  `"remove the Admin role from"` / `"delete"`). The UI disables the
  control up front with the reason, as it already did for suspend.
- **Evidence:** Rust test `users_update_role_removal_last_admin_refused`;
  verify driver check (demote second admin allowed; demote last
  refused with `VALIDATION_FAILED`).

### H4 — `auth.me` implemented — DONE

- **Gap:** `auth.me` existed in `src/shared/ipc.ts` and the preload
  and was called best-effort by `api.ts` `refreshSession`, but had no
  engine dispatch arm — session refresh silently did nothing.
- **Fix:** engine `auth.me` returns username/displayName/roles/
  permissions/mfaEnabled/mfaSetupRequired/status for the caller's
  session (no permission beyond a valid session). `refreshSession`
  is now a real re-fetch, not best-effort.
- **Evidence:** Rust test `auth_me_returns_identity_and_sees_role_changes`;
  verify driver checks (identity returned; unknown session refused
  `SESSION_EXPIRED`; role change visible).

### H5 — `users.delete` implemented — DONE

- **Gap:** no user-deletion method existed.
- **Fix:** `users.delete` (`user:admin`): self-delete refused;
  last-active-admin delete refused; hard delete; target's sessions
  revoked; audit + `molecule.security.user_deleted` event. Audit rows
  are append-only and untouched (the deleted username stays readable
  in the trail); ITSM records keep their stored reporter/owner strings.
- **Evidence:** Rust test `users_delete_guards_and_effects` (incl. the
  last-admin guard reached via a caller holding `user:admin` without
  the Admin role); verify driver checks (delete works, login fails
  after, audit rows survive — 4 rows before and after).

### H6 — Password-change-required + secure recovery flow — DONE

- **Gap:** the `PASSWORD_CHANGE_REQUIRED` error code existed but no
  endpoint or flow implemented it; the Recovery page simulated a
  code-based reset that does not and will not exist.
- **Fix (engine):** `auth.changePassword` rewritten with a pending
  path following the MFA pending-session pattern — password verified
  at login → pending session with `passwordChangeRequired: true`, no
  `sessionId`, no `login_succeeded` event; the pending token is
  single-use (revoked with all other sessions on success) and 8 h
  bound; the change returns a full session, or a fresh MFA pending
  session when MFA is enabled. The full-session path still requires
  the current password and returns `{"changed": true}`. A flagged
  live session may only call `auth.changePassword` or `auth.logout`
  (`require_session` enforcement).
- **Fix (UI):** new `ChangePassword` page (pending mode: new password
  only; current-session mode: current + new); `/change-password`
  route; Login handles `passwordChangeRequired` before the MFA
  branch; the mid-session handler routes to the change page instead
  of signing the user out. **Recovery rewritten as the honest
  admin-assisted flow** (see H7); the simulated code reset is removed.
- **Design decision recorded:** admin-assisted reset IS the secure
  recovery flow for this local-first app (no mail channel): audited,
  session-revoking, forces change on next login. No self-service
  email/SMS recovery. Recovery codes are an MFA method at sign-in
  only, never a password-reset mechanism.
- **Evidence:** Rust tests `password_change_required_flow`,
  `password_change_required_then_mfa`,
  `flagged_live_session_gets_password_change_required`;
  verify driver (temporary-password flow end to end, single-use
  pending, old password refused); headless Electron screenshot
  `docs/screenshots/step13/01-change-password-1440.png` (visually
  checked: new-password-only form, correct copy).

### H7 — Admin password reset + admin MFA reset — DONE

- **Gap:** no recovery flow for a locked-out or MFA-locked user.
- **Fix:** `auth.adminResetPassword` (`user:admin`, self refused,
  default `mustChangePassword: true`, min-length validated, revokes
  the target's sessions, clears lockout counters, audit +
  `molecule.security.password_reset`; the new password is never
  returned, logged, or emitted). `auth.adminResetMfa` (`user:admin`,
  self refused, clears TOTP secret/enabled flag/recovery codes,
  revokes sessions, audit + `molecule.security.mfa_reset`; no codes
  are issued to the admin — the user re-enrols via `auth.setupMfa`,
  which the Shell already prompts from `mfaSetupRequired`).
  `users.create` accepts `mustChangePassword` (engine default false;
  UI defaults it on). Users page gains Reset password (own dialog,
  temporary password + must-change checkbox), Reset MFA, and Delete
  actions, plus a must-change badge.
- **Evidence:** Rust tests `admin_reset_password_is_the_recovery_flow`,
  `admin_reset_mfa_clears_enrolment`; verify driver (reset → old
  refused → temp returns `passwordChangeRequired` → change → login;
  self/non-admin refusals `VALIDATION_FAILED`/`PERMISSION_DENIED`);
  screenshot `02-users-admin-actions-1440.png` (visually checked).

### H8 — Security-event acknowledge — DONE

- **Gap:** no way to mark a security event as triaged.
- **Fix:** `aaa.securityEvents.acknowledge`, gated like the list
  (`audit:read` or `aaa.intent:read`); sets `acknowledged_by/at`;
  re-acknowledge updates the marker (latest wins); audit +
  `molecule.security.security_event_acknowledged`. The UI shows who
  acknowledged an event and when, with an Acknowledge button per
  open event.
- **Gate semantics (verified, deliberate):** the gate mirrors the
  list gate, so a Read-Only user — who can list events — CAN
  acknowledge. Acknowledging is a triage marker, not a privileged
  mutation. A user with neither permission is refused
  (`PERMISSION_DENIED`, verified with a zero-permission role).
- **Evidence:** Rust test `security_event_acknowledge` (lockout via
  5 failed logins); verify driver (acknowledge sets who/when,
  re-acknowledge, read-only can, no-permission cannot); screenshot
  `03-security-events-acknowledge-1440.png` (visually checked).

### H9 — Heartbeat / watchdog (A-D5) — DONE

- **Gap:** Track A observed the engine alive but not answering, once,
  unreproduced; no heartbeat or watchdog existed beyond the startup
  `app.ping`.
- **Fix (the decided mechanism):** main-process heartbeat — `app.ping`
  every 30 s while ready (`MOLECULE_HEARTBEAT_MS` env override, min
  1000 ms, for tests), 5 s timeout. A missed heartbeat is treated
  exactly like a crash: the wedged child is killed first
  (`terminateChild`: SIGTERM, then SIGKILL after a 1 s grace), then
  one automatic restart; after that, the honest down state with a
  manual restart. A wedged engine can never leave the UI showing
  stale "ready" for longer than one interval plus timeout.
- **Evidence:** verify driver Part B2 wedge test — fake engine
  (answers the first ping/getStatus, then goes silent while staying
  alive) via `MOLECULE_ENGINE_PATH`, `MOLECULE_HEARTBEAT_MS=2000`:
  exactly 2 engine starts (one automatic restart, no loop), app
  still alive and answering CDP, Electron process still running.

### H10 — Session / permission edge cases — DONE (verified)

- Expired sessions are refused (absolute + idle expiry, via
  out-of-band DB timestamp edits + engine restart) — Rust test
  `expired_sessions_are_refused`.
- A live session flagged mid-session gets `PASSWORD_CHANGE_REQUIRED`
  on its next call (out-of-band DB flag) — Rust test
  `flagged_live_session_gets_password_change_required`.
- Pending sessions are single-use — verify driver check.
- `roles.update` already guards built-in role permissions (reviewed,
  no work needed). `require_session` already handles pending
  sessions, absolute/idle expiry, revoked sessions, suspended users
  (reviewed, no work needed).

### H11 — Log-redaction adversarial test — DONE (no leak found)

- **Test:** an incident description containing a fake token
  (`SECRET-TOKEN-ABC123XYZ`), a pasted `Authorization: Bearer`
  header, and a recovery-code-shaped string (`ABCD-EFGH-IJKL-MNOP`)
  must appear in NO engine stderr line, NO outbox payload, and NO
  audit row.
- **Result:** all 9 checks pass. Outbox payloads carry ids only;
  audit rows carry actor/action/resource, not free text. (The
  description itself is stored in the incident record, as it must
  be — the guarantee is about the log/outbox/audit surfaces.)
- **Evidence:** verify driver redaction section (separate engine,
  stderr piped).

### H12 — Audit-chain and secret-store review — REVIEWED, no code change

- Audit chain verified valid after the 1000-incident bulk load
  (`audit.verifyChain`: 1043 checked, valid).
- **Residual risk recorded (not fixed):** `verifyChain` detects
  modification, not tail truncation — deleting rows from the end of
  the audit table is undetectable by the chain. Audit deletion
  requires direct DB access and no method exists for it; the risk is
  accepted and recorded here, not hidden.
- **Pattern reviewed:** `audit()` calls outside transactions are
  best-effort (a DB failure would fail the operation too — low risk);
  all new Step 13 methods emit inside the transaction.

### H13 — Lockout / expiry wall-clock — DONE (verified live)

- `lockoutMinutes: 1`, 5 failed logins → `ACCOUNT_LOCKED` on the
  correct password → wait ~61 s → login succeeds. Lockout policy
  restored afterwards. Evidence: verify driver (live 61 s wait).

### H14 — Performance smoke — DONE (measured, not asserted from theory)

- 1000 incidents created in 653 ms (~1531/s); paging the full set
  (5 × 200) in 207 ms, bound 10 000 ms. Evidence: verify driver
  (measured on this sandbox; host numbers will differ).

### H15 — Retention / deletion — DONE (verified)

- Deleted incident leaves the search index (search `DELME` → 1 hit
  before, 0 after, with outbox dispatch + polling for the index
  catch-up). Deleted user's audit rows are retained (4 rows before
  and after the delete). Evidence: verify driver.

### H16 — Accessibility pass (Phase D bar) — DONE

- ARIA audit over the three new/changed pages (change-password,
  Users, Security Events): 0 buttons without names, 0 inputs without
  labels. Plus a regression check that admin actions are disabled
  for a read-only user (the engine enforces `user:admin`; the UI
  must not offer what it cannot do). Evidence: verify driver Part B
  CDP checks; screenshots visually checked.

## 2. Migration

- **v15** (`rust/src/migrations.rs`): `users.must_change_password`;
  `security_events.acknowledged_by` / `acknowledged_at`;
  `event_schemas` rows for `molecule.security.user_deleted`,
  `password_reset`, `mfa_reset`, `security_event_acknowledged`.
- Fresh DB migrates to v15; a Step 12 DB migrates forward with user
  + security-event rows intact (new columns defaulted). Evidence:
  Rust migration tests
  (`v15_adds_step13_columns_and_event_registry`,
  `v14_db_upgrades_to_v15_with_user_data_intact`) + verify driver
  surface checks.

## 3. Design decisions recorded in Step 13

1. **Admin-assisted reset is the recovery flow** (H6/H7). No
   self-service email/SMS recovery; no password reset by recovery
   code.
2. **Pending sessions follow the MFA pattern** (H6): single-use,
   8 h bound, consumed on change.
3. **DEK fail-closed, no rotation** (H2): corrupt key → refuse to
   start; recovery is backup restore or accepting secret loss.
4. **Acknowledge gate mirrors the list gate** (H8): triage marker,
   not a privileged mutation.
5. **Heartbeat: 30 s / 5 s, one auto-restart, then honest down**
   (H9): a wedged engine can never show stale "ready" longer than
   one interval plus timeout.
6. **`users.delete` is a hard delete; audit is append-only** (H5).

## 4. Reviewed and left unchanged (with reasons)

- **DEK rotation (D-17):** deferred by user decision; needs a
  dedicated design, never folded into a step. (H2)
- **Laya production wiring (OPEN-9-1):** still open; no live Laya
  inference, no ONNX/Laya crates added in Step 13.
- **Elasticsearch Model B (OPEN-11-1):** still open; not shipped.
- **Kafka producer (OPEN-13) / rdkafka:** not added in Step 13; the
  conditional approval covers verification-first, not a silent add.
- **The 2026-12-01 ~11:54 direction-only resolutions** (Approver
  gains `itsm.incident:read`, companion grants, Helix AR-JWT
  lifecycle, notifications topic, etc.): recorded in docs only
  (commit `6edccc7`); not implemented in Step 13 — they are a
  pending implementation decision for the user, not Step 13 scope.
- **`roles.update` built-in guard, `require_session` expiry/
  revocation handling:** already correct; reviewed, untouched.
- **Packaging:** evaluated, not adopted — see the packaging
  evaluation note. No release cut.

## 5. Defects found and fixed during Step 13

- **DEK silent re-key (H2):** the highest-severity find — a corrupt
  key silently destroyed access to all encrypted secrets. Fixed
  fail-closed.
- **Last-admin role removal (H3):** unguarded brick-the-instance
  path in `users.update`. Fixed.
- **Bridge `auth.changePassword` routing:** the pending path returns
  a `LoginResponse` that must survive the bridge; the original
  `NULL_RESULT_METHODS` entry would have swallowed it. Fixed with a
  dedicated case (normalise `{"changed": true}` to null, pass the
  `LoginResponse` through).
- **Test-harness defects (fixed in the tests, not the product):**
  harness `restart()` dropping the `Rpc` whose `Drop` deleted the
  shared data dir; role change revoking sessions (re-login needed);
  admin reset revoking sessions; DEK stat racing engine startup
  (ping first to synchronise); verify-script fixture bugs (search
  catch-up backlog after the 1000-incident load — fixed with outbox
  dispatch + polling; the Users-page badge check racing the
  tempuser password change — fixed with a second flagged user).
- **Verify-script expectation corrected, not a product bug:** the
  read-only acknowledge check — the engine deliberately allows it
  (H8); the check now asserts the deliberate gate instead.

## 6. Residual risks (carried forward)

- **R-13-1 Audit-chain truncation undetectable** (H12): tail
  deletion is not detected by `verifyChain`. Requires direct DB
  access; no method exists. Mitigation: none in-app; file-level
  backups are the control.
- **R-13-2 Audit-outside-transaction pattern** (H12): best-effort
  audit calls outside transactions; low risk (a DB failure fails
  the operation too), but the pattern persists in older code.
- **R-13-3 No DEK rotation/escrow** (H2/D-17): long-lived DEKs;
  corrupt-key recovery is backup restore or secret loss.
- **R-13-4 No live-tenant / host verification:** no live-tenant
  adapter tests exist (no credentials); Docker is unavailable in
  this sandbox; the packaging trial was not run on the Fedora host
  (see the packaging evaluation note, OPEN-D22-2).
- **R-13-5 OPEN-12-1 un-gating:** a met verdict does not un-gate
  `change.risk`, and the gate's evaluation condition cannot
  currently be satisfied because evaluation refuses gated use
  cases — a separate future approved step.

## 7. What was NOT verified (honest list)

- No live Laya inference (OPEN-9-1 open).
- No live Elasticsearch cluster check (OPEN-11-1 open).
- No Docker-based packaging trial (Docker unavailable in sandbox).
- No packaged-app trial on the Fedora 42 host (no host access).
- No live-tenant adapter tests (no credentials exist).
- MFA-variant password-change flow is covered by the Rust test with
  a real TOTP enrolment, not by the stdio verify driver (the driver
  has no TOTP generator); admin MFA-reset enrolment-clearing is
  likewise Rust-test-only.

## 8. Verification evidence (final sweep)

- `cargo test --release` — **240 passed, 0 failed** (13 binaries:
  95 + 14 + 23 + 5 + 10 + 8 + 12 + 22 + 16 + 12 + 9 + 5 + 9).
- `cargo clippy --release` clean; `cargo fmt --check` clean.
- `npm run typecheck` clean; `npm run build` clean.
- `scripts/step13-verify.mjs` — **95 checks, 0 failures** (Part A
  engine + log rotation; Part B Electron screenshots + ARIA +
  wedge test). Re-run after every fix; final run 2026-12-01.
- `rust/tests/itsm_step13_tests.rs` — **12 tests, 0 failures**;
  same file on the stashed Step 12 tree: **0 passed, 12 failed**
  (regression property verified).
- `scripts/log-rotation-test.mjs` — 13/13.
- Screenshots `docs/screenshots/step13/` (3) visually checked.
- No stray processes left running (all engines/Electron stopped;
  temp dirs removed).
