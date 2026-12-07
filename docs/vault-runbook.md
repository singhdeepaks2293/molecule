# Vault runbook (issue #36, Phase 1)

The vault is a lightweight module filling a void, not a full-scale
vault product. It evolves the existing secret store: per-version
DEKs wrapped by a versioned KEK (AES-256-GCM, cipher-suite v1),
consumer bindings enforced at every use, two-stage audit, KEK
rotation with crash-safe retirement, and a destruction register.

**Lose the KEK, lose the secrets.** There is no escrow by default.
A tested recoverable key backup is the only recovery from KEK
loss. The UI warns before destructive key actions; this runbook
says it plainly too.

## Deployment classes (§3.11)

1. **Supported** — OS secret service present; KEK in the keyring;
   state `Running`.
2. **Degraded, accepted by an operator** — file-backed KEK
   (`dek.key` / `dek-vN.key`, 0600, mode repair), state
   `DegradedFallback`. This is the supported Docker container
   mode. It requires a durable operator acknowledgement
   (`vault.degraded.acknowledge`, audited, revocable) before
   production integration credentials may be stored or resolved.
   Acknowledgement never makes it equivalent to `Running`.
   Threat model: an attacker with both the database and the key
   file can decrypt all secrets. Mitigations are operational and
   mandatory: key file on a persistent named volume (never an
   ephemeral container layer), root-owned 0600, backed up
   separately from the database. The container runs as root today;
   least-privilege is a recorded follow-up.
3. **Not permitted for production integration credentials** —
   set `deployment_class = 3` via `vault.config.set`; the engine
   refuses to store or resolve production integration credentials
   regardless of acknowledgement.

Promotion to Running: provide a secret service on the host
(libsecret/dbus or host keyring), run `vault.promote` (migrates
KEK material into the keyring, verifies round-trip, removes file
keys only after verification), restart, verify `vault.status`
reports `running`. A failed promotion leaves the previous mode
intact.

## Files and off-host inventory

All mode 0600 in the data directory, with off-host copies in
`MOLECULE_VAULT_OFFHOST_DIR` (default `<data_dir>/vault-offhost`).
**The default directory is only genuinely off-host when the
operator mounts or replicates it off the host** — set the env var
to a replicated location and record it here for your deployment:
`OFFHOST_LOCATION: <operator to fill in>`. Confirmation means
write + fsync + read-back hash verification by the engine.

| File | Purpose |
|---|---|
| `vault-creation-seq-reservations.jsonl` | Creation-seq block reservations (hash-chained). Never inside the DB backup set; preserved across restores; only extends, never restored from an old backup. |
| `destruction-register.jsonl` | Destruction evidence (hash-chained, append-only). Engine appends only; operators never hand-edit. |
| `vault-chain-checkpoints.jsonl` | Chain checkpoints (second retention beside the audit log). |
| `vault-audit-write-failures.jsonl` | Audit-write failure accounting fallback. |
| `vault-audit-assignment-records.jsonl` | Durable assignment records for the audit-state allocator; retained until each sequence is durably resolved. |
| `vault-audit-unresolved-fence.json` | Unresolved-N fence record (recovery metadata). |
| `vault-audit-degraded.marker` | Audit-degraded hint (not authority; startup reads the assignment anchor). |
| `vault-creation-seq-recovery.json` | Replica-repair recovery state. |
| `vault-creation-seq-reservations.displaced-<UTC>.jsonl` | Displaced local reservation log forensic artifact; never deleted by the engine. Investigate before disposing manually. |
| `dek.key`, `dek-vN.key` | File-backed KEK versions (class 2 only). |

Retention (operator-configured via `vault.config.set`, recorded
here): DB backup retention default 30 days (7–90), deleted by the
backup job at expiry with metadata-only deletion logs; off-host
copies follow the same window at every inventoried location.
Audit retention and destruction-register retention must be >= the
longest backup/snapshot retention — checked at restore; a
violation refuses the restore as a configuration error. Snapshot
retention (default 30 days) is outside vault control; the
deployment owner expires snapshots. A snapshot taken before a
destruction can restore pre-destruction state until it expires.

Destruction is **destroyed (logically)**: material is
unrecoverable through vault interfaces and the live DB. It is not
a claim of secure erasure from all media. WAL is checkpointed in
destruction cleanup; periodic `VACUUM` in maintenance improves
free-page hygiene.

## Key backup and restore drill (§3.7)

Export (interactive passphrase entry only; no RPC takes a
passphrase):

```
molecule-engine vault-key-export /path/to/key-backup.json
molecule-engine vault-key-import /path/to/key-backup.json
molecule-engine vault-key-import /path/to/key-backup.json --rollback
```

Format `molecule-vault-key-backup` v1: Argon2id (64 MiB/3/1) +
AES-256-GCM, AAD bound to all header fields, strict closed-schema
import validation, crash-safe multi-key import state machine
(`complete` / `failed` / `partial`). Store the key backup
separately from the database backup at 0600; record its location
here (not in the database): `KEY_BACKUP_LOCATION: <operator>`.
Without a recoverable key backup there is no complete recovery
procedure.

Restore, four steps in order, no vault traffic until step 4:

1. **Key restoration** — import the key backup or restore key
   files; `vault.status` shows every referenced KEK present.
   Restore never silently mints a new key; a missing KEK fails
   closed naming the version.
2. **Database restoration** — restore the DB; the reservation log
   is preserved (never overwritten from backup) and the counter
   reconciles from its confirmed ceiling. Divergent reservation
   histories fail closed; a same-range different-bytes entry is
   recovered by canonical replica repair; a missing log with no
   verifiable copy fails closed unless the audited override
   (`vault.config.set reservation_override`) names the residual
   reuse risk.
3. **Destruction reconciliation** — `vault.restore.reconcile`
   with the backup timestamp: register chain verified, destructions
   newer than the backup re-applied, retention invariant checked,
   off-host register copy validated by checkpoint prefix-anchor.
4. **Release readiness** — startup reconciliation (pending
   outcomes flushed, open attempts closed honestly, probe write
   succeeds); decrypt multiple secrets as the drill's proof.

**Restore drill is a Phase 2 gate**: runbook + drill tested and
verified on the target host, degraded acknowledgement recorded
(class 2), retention policy configured, and the drill exercising
register comparison, reservation fast-forward, host-loss/old-backup,
missing-log fail-closed, divergent-history fail-closed, and
pending-reservation reconciliation — before any Phase 2 credential
is stored.

## Audit guarantees (§3.4)

- No release without a durable stage-1 attempt record.
- Every release is followed by a best-effort durable outcome
  record (`released` means handover to the trusted in-process
  consumer completed; it does not mean the external system used
  the credential successfully). The vault never hands plaintext
  to a subprocess.
- The gap is detectable and reconcilable: open attempts close as
  `released` only with durable pending-outcome evidence, otherwise
  `outcome_unknown`. A successful probe never retroactively
  evidences a past release.
- RecordedAttemptCount = committed individual stage-1 records +
  committed aggregated stage-1 events. Attempts whose evidence did
  not commit are reported separately as audit-write failures under
  the audit-degraded policy, never silently counted.
- Thresholds: audit-degraded at pending backlog > 100 or 10
  consecutive audit-write failures; double failure (outcome +
  pending-outcome) enters immediately. Health reports
  `audit_write_accounting: failed` when both durable accounting
  paths fail.
- Rate limiting: lockout after 5 failed attempts per
  (principal, consumer) / (principal, secret) in 5 minutes,
  independent of aggregation.

## Operations

- KEK rotation: `vault.kek.rotate` (Admin, confirmed). Re-wrap
  only; secret values are never re-entered. Old KEK retires only
  after every record verifies under the new KEK, the
  checkpoint-before-retirement gate passes, and external material
  is removed and verified absent. A `destroying` version holding
  material blocks retirement — wait for cleanup; no deadline or
  override bypasses the zero rule.
- Reservation block size default 1000 (100–10000 via
  `vault.config.set reservation_block_size`); proactive reservation
  on the maintenance path when headroom falls below
  `min(max(100, block/10), block/2)`.
- Binding migration runs at startup; orphans block enforcement
  with a report (fix references, re-run `vault.migration.run`;
  `vault.migration.reset` only while enforcement is off).
- Workflow `$secretRef` resolves at dispatch only for definitions
  bound as `workflow:<definitionId>` consumers; refused in branch
  conditions and loop items; workflows hold no `vault:*` permission.
