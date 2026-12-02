# Molecule ITSM — Step 15 Evidence Design (OPEN-R5)

**Status: DESIGN ONLY — NOT IMPLEMENTED. 2026-12-02.**
This document closes OPEN-R5: the evidence store design — what
is stored, how it is addressed, what goes in events, how it is
classified, retained, permissioned, and deleted.

**Ground truth (verified against the tree at commit `39e8a00`;
RE-BASELINED 2026-12-02 to commit `deaec11`, the Kafka
expansion at migration v17 — re-checked at `deaec11`: the
tables cited below are unchanged by the expansion; no
content-addressed store, no `device_evidence` table, no
evidence retention class, no evidence permission rule, and
no secret-scan-on-persist step exist yet):**

- Evidence already exists in scattered forms, and this design
  unifies them rather than replacing them silently:
  - `itsm_change_execution_log` (`rust/src/migrations.rs`):
    `id`, `change_id` FK, `step_position`, `step_title`,
    `started_at`, `finished_at`, `outcome`, `failure_kind`,
    `detail`, `actor`, `created_at` — a per-step execution
    log. Its `detail` is text, not a content-addressed
    reference.
  - `itsm_problem_evidence` (`rust/src/migrations.rs`):
    `id`, `problem_id` FK, `kind`, `reference`, `note`,
    `created_by`, `created_at` — a reference-only evidence
    row (a `reference` string, not content). This is the
    closest existing pattern to what this doc proposes, and
    the new store follows its shape: reference, not content,
    in the row.
  - `itsm_changes.dry_run_result_json` and `backup_ref`
    (same file): the dry-run result is stored as JSON on the
    change row; the backup is a *reference* (id/path), never
    the backup content (Change doc §6.3).
  - `itsm_incident_attachments` / `itsm_change_attachments` /
    `itsm_problem_attachments` (same file): attachments are
    metadata only (S-05: remote reference, never file
    contents — Open Decisions S-05).
  - The event mandate: payloads carry ids/states/codes/hashes
    only — no configs, command text, device output,
    credentials or free text (Event Architecture §2.6).
  - Retention: the Retention Policy Table doc
    (`MOLECULE_ITSM_RETENTION_POLICY_TABLE.md`) decides D-21
    and S-12: default retention is **none automatic** for
    every class; deletion is explicit and permission-gated;
    deleting a change deletes its evidence trail (and the
    deletion reason must state this).
- What does NOT exist: no content-addressed store, no
  `device_evidence` table, no evidence retention class, no
  evidence permission rule, no secret-scan-on-persist step.

## 1. Principles

1. **Content-addressed, hash-referenced, append-only.** An
   evidence record is identified by the SHA-256 hash of its
   content. The same content stored twice is one record (the
   second store is a reference to the first). Nothing is ever
   updated in place: a corrected artifact is a new record
   with a new hash, linked to the old one. The store is
   append-only in the same sense as the audit chain: rows are
   added, never edited; deletion is the only removal, and it
   is explicit, permission-gated, and audited (D-21).
   **Reconciliation (Step 15 review, 2026-12-02):**
   append-only vs. retention deletion — content is never
   updated in place; deletion is a lifecycle transition
   (soft-delete + file sweep, §8), audited, whole-object.
   Deletion does not edit history; it ends the object's
   lifecycle.
2. **Events carry ids + hashes only.** An event that says
   "evidence was stored" carries `evidenceId` + `sha256` +
   `kind`. It never carries the content, a fragment of the
   content, or a summary that quotes the content. A consumer
   that wants the content fetches it through a
   permission-checked Core method (`evidence.get`), never
   from the event stream.
3. **Evidence is part of the record it evidences.** An
   executed change's evidence is part of the change record
   (Retention doc: "deleting the change deletes its evidence
   trail — the deletion reason must state this"). Evidence
   does not outlive its record by default, and does not get a
   longer retention than its record.
4. **No secrets in evidence, by construction.** Evidence is
   secret-scanned and redacted BEFORE persisting (§5). A
   scan hit does not silently drop the artifact — it
   quarantines it and records the redaction — but a secret
   value never lands in the store in the clear.
5. **One store, many producers.** Change execution (Relay),
   verification, precheck, dry-run, backup, problem
   investigation, and incident resolution all write evidence
   to the same store with the same rules. The store does not
   know or care which feature produced the artifact; it knows
   the record it belongs to, its kind, its hash, and its
   retention class.

## 2. What is stored vs. what goes in events

### 2.1 Stored (the evidence record)

| Kind | Content | Produced by |
|---|---|---|
| `config` | Raw device configuration text (running, and startup where fetched) | `config.fetch`, `config.backup`, `config.apply` (before/after) |
| `diff` | The computed diff between a stored plan and the device's current config | `config.diff` |
| `output` | Raw device output (command output, `show` results, verification check output) | `precheck.run`, `verify.run`, `inventory.collect` (structured facts are the result; the raw output is the evidence) |
| `dry-run-report` | The dry-run result: what would change, per the device's dry-run/candidate mode | `config.dryrun` |
| `backup` | The backup artifact (the running config as fetched for backup, plus its hash) — stored as content here, referenced by `backup_ref` on the change row | `config.backup` |
| `rendered-plan` | The whitelist-validated rendered plan (the stored plan the job applied) | `plan.render` |
| `facts` | Structured inventory facts (platform, version, interfaces, serial) as JSON | `inventory.collect` |
| `note` | A short operator note attached as evidence (text, ≤ 4 KiB) | Human evidence entry on any record |

### 2.2 In events (ids + hashes only)

An event about evidence carries: `evidenceId`, `sha256`,
`kind`, `recordType` + `recordId` (the change/incident/
problem it evidences), `createdBy`, `createdAt`. Nothing
else. In particular: no config fragment, no diff hunk, no
output line, no credential, no free text. The event is the
pointer; the store is the content.

### 2.3 What is NOT stored as evidence

- Credential values, session tokens, private keys — never
  (a scan hit quarantines, §5).
- The full device output of a command that returned a
  credential (e.g. a `show running-config` that includes
  `enable secret` lines): the artifact is stored REDACTED
  (the secret spans replaced, the redaction recorded), never
  in the clear and never dropped silently — dropping it
  would destroy the proof of what the device contained.
- Attachments' file contents (S-05: references only).
  Evidence is not a way around the attachment rule: a file
  uploaded as an attachment stays a reference; a file
  produced by the Relay as evidence is content-addressed
  store content, and the two are not interchangeable.

## 3. The record (PROPOSED migration v18 — `device_evidence`)

```sql
-- PROPOSED, not applied. Table name and columns are the design;
-- the migration number follows the Device Model doc's v18 list.
CREATE TABLE device_evidence (
    id TEXT PRIMARY KEY,              -- ev_… (Core-assigned)
    sha256 TEXT NOT NULL,             -- SHA-256 of the stored (post-redaction) content
    kind TEXT NOT NULL,               -- §2.1 vocabulary
    record_type TEXT NOT NULL,        -- change | incident | problem | request | ci
    record_id TEXT NOT NULL,          -- the record this evidences
    job_id TEXT,                      -- the Relay job that produced it, if any
    storage_ref TEXT NOT NULL,        -- where the bytes live (§4)
    size_bytes INTEGER NOT NULL,
    retention_class TEXT NOT NULL,    -- §6 — inherited from the record
    sensitivity TEXT NOT NULL,        -- §6 — public | internal | restricted
    redacted INTEGER NOT NULL DEFAULT 0,  -- 1 if the secret scan redacted spans
    redaction_log TEXT NOT NULL DEFAULT '[]',  -- which patterns matched, where
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    deleted_at TEXT,                  -- soft-delete; see §8
    deleted_by TEXT,
    UNIQUE (sha256, kind, record_id)  -- same content for the same record is one row
);
CREATE INDEX idx_device_evidence_record ON device_evidence(record_type, record_id);
CREATE INDEX idx_device_evidence_hash ON device_evidence(sha256);
CREATE INDEX idx_device_evidence_job ON device_evidence(job_id);
```

**Content-addressing semantics:** `sha256` is the hash of the
content as stored (after redaction). Two identical artifacts
for the same record collapse to one row (the UNIQUE
constraint). The same content for a DIFFERENT record is a
different row (the record is part of the identity — because
retention and permission follow the record, §6–§7, so sharing
a row across records would leak one record's retention into
another's). Deduplication across records is a storage
optimization (§4), not a row-sharing rule: the bytes may be
stored once, but each record holds its own row pointing at
them.

**Append-only:** rows are never UPDATE'd except for
`deleted_at`/`deleted_by` (soft-delete, §8). A corrected
artifact is a new row. The `redaction_log` is written once,
at insert, and never edited.

## 4. Storage location — RECOMMENDATION: files under the data dir

Two options were considered. The recommendation is **files
under the data directory** (one file per artifact, filename =
the SHA-256 hash, under `<data-dir>/evidence/<first-2-hex>/`).

| | SQLite blob (in `device_evidence.content`) | Files under the data dir (RECOMMENDED) |
|---|---|---|
| Why it fits | Single-file story preserved; backup = copy one file; transactions cover content + row atomically | Evidence bodies are large (up to 10 MiB each, §2.4 of the Relay Design doc); SQLite blobs of that size bloat the single DB file, slow `VACUUM`/backup, and make the DB file's growth unpredictable. Files keep the DB small and fast, and let the OS page the content. |
| Cost | DB file grows by every artifact; a 50 MiB job (§2.4 cap) adds 50 MiB to `molecule.db`; backup and integrity-check times grow with it; a corrupt blob risks the whole DB file's usability | Two things to back up (DB + evidence dir) instead of one; the row and the file must be kept consistent (write file, fsync, then insert row; a crash between the two leaves an orphan file, cleaned by a periodic sweep — see below); file permissions must be enforced (`0600` per file, `0700` per directory, same as the DB). |
| Consistency | Atomic with the row | File written first (with a temp name + rename), then the row inserted in the same transaction as the event + audit row. A crash after the rename but before the row insert leaves an orphan file with no row: harmless (it is never referenced), and a periodic orphan sweep (PROPOSED: on startup, files with no row older than 24 h are deleted, audited as a count, not per file) reclaims it. A crash after the row insert but before the file fsync is prevented by fsync-before-insert. The row is never inserted for a file that does not exist and hash-verify. |
| Single-writer SQLite limit | N/A | **Noted explicitly (as the brief requires):** SQLite has a single writer. Evidence writes go through Core (the single writer), so the limit is not hit by concurrent evidence producers — they all funnel through Core's one write path. The limit DOES matter for monitoring/telemetry volume: if a future step wants high-frequency telemetry or metrics written to SQLite, that volume must not share the evidence write path, or it will serialize behind evidence writes. Telemetry/metrics are out of scope for this doc, but any future telemetry design must not assume concurrent SQLite writers. The evidence store's own volume (one artifact per job step, not per second) is well within a single writer's capacity. |

**File layout (PROPOSED):**

```
<data-dir>/
  molecule.db
  evidence/
    ab/
      ab12…ff        -- file named by its full SHA-256 hex, 0600
    cd/
      cd34…aa
```

Sharding by the first two hex characters keeps any one
directory small. The filename IS the hash: given a
`storage_ref` of `evidence/ab/ab12…ff`, Core verifies the
file's hash on read and refuses a mismatch (a mismatch is a
security event — the store's integrity failed — not a
"file not found").

**Docker web image:** the evidence dir lives in the same
named volume as `molecule.db` (`molecule-data` in the
Docker web compose, per MEMORY — the volume that makes the
admin account persist). No new volume, no new mount: the
evidence dir is a subdirectory of the data dir, so it rides
along with the existing volume. (See the Packaging doc §5.)

## 5. Secret scan / redaction before persisting

1. **Worker-side scan** (Relay Design §8): the worker scans
   every artifact before emitting its result. This is the
   first line.
2. **Core-side scan (this doc's requirement):** Core re-scans
   every artifact on receipt, BEFORE writing the file and
   inserting the row. The scan is the same engine as the
   event-payload secret scan (pattern matching for secret
   shapes + exact-match against the job's credential value,
   where Core knows it — Core resolved the credential, so it
   knows the exact string to check for, without logging it).
3. **On a hit:** the artifact is stored REDACTED (matched
   spans replaced with `[REDACTED]`), `redacted = 1`, and
   `redaction_log` records which pattern matched and at what
   byte offset (not the matched text — the log must not
   itself contain the secret). The job's result is still
   accepted (the evidence is real, just redacted); the
   redaction is visible to anyone reading the evidence, so
   nobody mistakes a redacted config for a complete one.
4. **On a scan failure** (the scanner itself errors): fail
   closed — the artifact is NOT stored, the job is marked
   `failed` (`failureKind: protocol-response`), and a
   security event is raised. A scanner that cannot run is not
   a scanner that passes everything.
5. **The canary test** (Relay Design §8.3) covers this store
   too: the canary strings must appear nowhere in the
   evidence index, the event payloads, or the logs — and the
   test asserts the redacted artifact's hash matches the
   stored file's hash (i.e. the redaction happened before
   the hash was computed, not after).

## 6. Sensitivity classification + retention class

- **Sensitivity** is a per-record field (`public | internal |
  restricted`), set at insert:
  - `restricted`: evidence that contains (or contained
    before redaction) credential-adjacent material, device
    configs with secrets, or output from a device in a
    restricted site. Readable only by Admin and by the
    change's executor/verifier (see §7).
  - `internal` (default): ordinary configs, diffs, outputs,
    dry-run reports. Readable by anyone with read access to
    the record it evidences.
  - `public`: never used for device evidence in practice
    (there is no public device evidence); the value exists
    so the vocabulary matches the ITSM-wide classification
    if one is ever adopted. A `public` evidence row on a
    device record is a data error and should be flagged.
- **Retention class is inherited from the record, never set
  independently.** An evidence row's `retention_class` is
  copied from the record it evidences at insert time (the
  change/incident/problem/request/CI's retention class, per
  the Retention Policy Table doc). The evidence never gets a
  longer retention than its record, and never a shorter one
  by accident. If the record's retention class changes, the
  change propagates to its evidence rows (audited, as a
  retention-class change on the record, not per row).
- **Default retention is none automatic** (D-21, Retention
  doc rule 1): evidence persists until its record is deleted
  or an opted-in retention run removes it. There is no expiry
  timer on evidence rows.

## 7. Permission model

**The evidence row's permissions are the permissions of the
record it evidences.** There is no separate evidence
permission, no `evidence:read` grant, and no evidence role.
Concretely:

- Reading an evidence artifact requires the same permission
  as reading the record it belongs to (`itsm.change:read`
  for a change's evidence, `itsm.incident:read` for an
  incident's, `itsm.cmdb:read` for a CI's). The read method
  (`evidence.get`, PROPOSED — Step 16) checks the record's
  permission first, then the evidence row's sensitivity
  (`restricted` narrows the reader set to Admin +
  executor/verifier, even if the caller could read the
  record).
- Writing evidence is not a user operation at all: evidence
  is written by Core on receipt of a Relay result, or by the
  engine when it records a dry-run/backup/verification
  outcome. There is no user-facing "upload evidence" method
  in Step 16's scope (if one is ever wanted, it needs its
  own permission and its own scan — it is not smuggled in
  here).
- Listing evidence for a record is part of reading the
  record: the record's detail view includes its evidence
  list (ids, kinds, hashes, created-by/at — never content).
  Content is fetched one artifact at a time, through the
  permission-checked read.
- The search index (FTS5/ES) indexes evidence *metadata*
  (kind, record, hash, created-by) — never content. Device
  configs in a search index would be a secrets store by
  another name (Security doc §10: "No secrets in indexes").

## 8. Deletion propagation (D-21)

- **Deleting the record deletes its evidence.** When a
  change/incident/problem/request/CI is deleted (explicit,
  Admin, audited, per D-21), its evidence rows are
  soft-deleted in the same transaction (`deleted_at`,
  `deleted_by` set), and the files are deleted from the
  evidence dir by a follow-up sweep (the sweep is audited
  as a count + the record id, not per file — a per-file audit
  row for a 50-artifact job is noise). The deletion reason
  for the record must state that its evidence trail is
  deleted (Retention doc: the change row's deletion reason
  must state this).
- **Deleting a single evidence row** (without deleting its
  record) is an Admin-only, audited operation with a reason,
  and it is refused while the record is in a non-terminal
  state (you cannot delete the evidence of an open change —
  that would destroy the proof while the work is still
  live). The file is deleted by the same sweep; the row is
  soft-deleted immediately so it stops being readable.
- **Retention runs** (opted-in, per D-21) that purge a
  record class purge its evidence rows and files in the same
  run, with the run itself audited (Security doc §8:
  retention-policy run).
- **Outbox/DLQ:** evidence deletion does not delete the
  events that referenced the evidence (events are the audit
  trail of what happened; they carry hashes, not content, so
  deleting the content does not leak anything and does not
  need to rewrite history). A `*.deleted` event for the
  record is the tombstone; event payloads are redacted on
  replay if the record is gone (Event Architecture §8 —
  unresolved detail, noted here, not decided here).
- **Backups:** the evidence dir is part of the data-dir
  backup (same volume, §4). A backup taken before a deletion
  still contains the deleted evidence — that is the nature of
  backups, and the retention policy must say so (the
  Retention doc's backup rule governs; this doc does not
  invent a backup-purge mechanism).

## 9. Open items from this document

- **OPEN-15-R5-1** — The exact secret-pattern list for the
  Core-side scan (§5): built from the existing emission-time
  scan + the per-job credential exact-match check in Step 16.
- **OPEN-15-R5-2** — Orphan-file sweep cadence (PROPOSED: on
  startup, files with no row older than 24 h) — confirm in
  Step 16.
- **OPEN-15-R5-3** — Evidence-file backup/restore procedure
  for the Docker web image (same volume as the DB — verify
  on the host that a volume backup captures the evidence dir).
- **OPEN-15-R5-4** — Whether `evidence.get` should stream
  large artifacts (up to 10 MiB) over stdio NDJSON (which has
  a 1 MiB line limit, Relay Design §2.4) or return a
  file-reference the renderer reads another way. The 1 MiB
  line limit means a 10 MiB artifact cannot travel as one
  JSON-RPC result — this needs a chunked-read or a
  local-file-read design in Step 16, and it is flagged here
  rather than assumed away.
