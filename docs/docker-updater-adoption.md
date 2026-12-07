# Docker updater — operator adoption runbook (issue #35, Phase 2)

Adoption is a one-time, operator-present procedure (plan D10). It must
not silently change the running deployment: the only planned
interruption is one app recreate to add mounts/environment, taken
explicitly. Until that recreate, the running deployment is
byte-identical to before adoption.

Tooling: `scripts/adopt/adopt.mjs` (Node stdlib, argv-only Docker /
Compose / git invocations). Pure logic lives in `scripts/adopt/lib.mjs`
and is unit-tested in `tests/docker-updater/`.

## What adoption installs

- `molecule-updater` sidecar service under the `updater` Compose
  profile: no published ports, internal network only, read-only
  rootfs, `cap_drop: [ALL]`, `no-new-privileges`. The sidecar
  process runs non-root (10003:10003) with ambient `CAP_CHOWN`
  only: the image entrypoint starts as root
  (`cap_add: [SETUID, SETGID, CHOWN]`) and `setpriv`-drops,
  because Compose `cap_add: [CHOWN]` with a non-root `user:` pin
  clears effective capabilities on exec and the `.env` chown
  EPERM'd live after gate+drain+stop (e0168488). A pre-gate
  `.env` write probe (temp chown to exact operator:10003 0640)
  refuses updates before build/gate if CHOWN is not effective.
  It is the **only** component with the Docker socket mounted.
- Volumes split by security domain (plan D1): signing keys, journal,
  backups, build checkout (sidecar-only); control (sidecar RW, app
  RO); repo (shared); rpc (engine listen / sidecar connect, web UID
  cannot traverse); data (app RW, sidecar RO). Repo/keys/journal/
  control are declared `external: true` with explicit
  project-prefixed names in `docker-compose.web.yml`: adoption
  creates and seeds them before the first Compose recreate, so they
  carry no Compose labels and a plain declaration warned "already
  exists but was not created by Docker Compose" on every `up`
  (live #35). Compose therefore uses but never creates/removes
  them (`down -v` leaves them; removal is explicit
  `docker volume rm`). Adopted deployments need no manual step —
  adoption creates them. A fresh non-adoption install must create
  the four once before its first `up` (exact commands in the
  compose file header; prefix is the Compose project name).
- The trusted helper image, built into the sidecar image as
  `/opt/helper.tar`, loaded via the Docker API at adoption and pinned
  by exact image ID in the adoption record/journal and
  `MOLECULE_HELPER_IMAGE_ID`. Candidate-image containers are never
  created as one-offs.
- Ed25519 signing keypair (private key only in the keys volume,
  public key + adoption marker + first signed attestation in the
  control volume), an encrypted key bundle handed to you before
  adoption completes, and the initial Compose definition snapshot in
  the journal.

## Security residual, stated plainly

Docker socket access is **root-equivalent on the host**. Mounting it
into the sidecar confines it to the smallest, least-exposed component;
it does not make the risk go away. A compromise of the sidecar is a
host compromise. The app container — which parses workflow
definitions, device output and browser input — never sees the socket,
the keys, the journal, or any credential that can act as
`system:update`.

After Admin approval, candidate code runs as the application with
full data-volume access including `molecule.db` and `dek.key`
(plan D1, B-01 Option A). Provenance checks and the prominent
candidate hash authorize *that exact commit*; they do not sandbox it.
A compromised canonical repository or an approved-but-malicious
commit can compromise all Molecule data. Signed releases are the
recorded follow-up.

## Prerequisites

1. Docker Engine + Compose v2 on the host, socket at
   `/var/run/docker.sock`. Rootless Docker / Podman are **not
   promised** — supported only where integration tests prove the
   required behaviour; otherwise the adapter is honestly unavailable.
2. The project directory path must be canonical: absolute, no symlink
   components, bind-mountable at the identical path inside the
   sidecar (path mirroring). Adoption refuses otherwise.
3. An empty sentinel directory **on the Docker data-root filesystem**
   (operator-created), mounted read-only for `statvfs` free-space
   measurement only. Example: `sudo mkdir /var/lib/docker/molecule-sentinel`.
   Where daemon-filesystem residence cannot be shown (Docker Desktop,
   remote daemon), adoption records disk preflight as unavailable and
   updates refuse at preflight rather than measuring the wrong
   filesystem.
4. A full data-volume backup, taken by you before the recreate and
   verified (step 6 below).
5. Build the sidecar image with **pinned CLI checksums**. The Docker
   and Compose CLIs are version-pinned in `Dockerfile.updater` and
   downloaded from the official release locations; the build fails
   closed without operator-supplied SHA-256 build args, because a
   checksum copied from memory is not a verification. Obtain them
   from the official Docker static release directory
   (`docker-<version>.tgz.sha256`) and the Compose release
   `checksums.txt`, then:

   ```sh
   DOCKER_CLI_SHA256=<from official release> \
   COMPOSE_CLI_SHA256=<from official release> \
   docker compose -f docker-compose.web.yml --profile updater build molecule-updater
   ```

   `ALLOW_UNVERIFIED_CLI_DOWNLOAD=1` exists only as an explicit
   weakening; adoption records the CLI versions actually present.
   Base images are tag-pinned, not digest-pinned (recorded follow-up:
   digest-pin on the operator host where digests can be verified).

## Evidence tiers (step 1 — record the deployed truth)

- **Tier 1 (verified):** image label
  `org.opencontainers.image.revision` present and agreeing with an
  independent source (server clone `HEAD`, build record).
- **Tier 2 (trusted baseline, preferred):** a fresh image is built
  from the operator-declared commit (must exist on canonical `main`)
  and redeployed in the planned recreate; verified by construction.
  Pass `--fresh-build`.
- **Tier 3 (unverified baseline):** exact image ID + declared commit
  on canonical `main` + your explicit attestation
  (`--attest-unverified-baseline`). The adoption record and UI carry a
  permanent `baseline-unverified` flag; the first update's confirm
  screen shows the full declared→candidate range with the flag.

Below Tier 3 — sources disagree, commit not on canonical main, no
exact image ID — adoption stops. A declared commit is never silently
promoted to verified provenance.

## Procedure

```sh
# 0. Dry run: evidence, existing-adoption check, sentinel, path checks.
node scripts/adopt/adopt.mjs plan \
  --project-dir /path/to/project \
  --commit <deployed-commit> \
  --sentinel-dir /var/lib/docker/molecule-sentinel

# 1. Review the Compose diff (printed, not applied).
node scripts/adopt/adopt.mjs compose-diff \
  --project-dir /path/to/project \
  --sentinel-dir /var/lib/docker/molecule-sentinel

# 2. Full backup of the data volume, then verify it (separate claims:
#    inventory, database integrity, dek format/correspondence).
#    With --helper-image, integrity + engine checks run inside the
#    helper image on a scratch copy — the host needs no sqlite3 and
#    the operator-owned (0700) backup dir is never bind-mounted.
#    `adopt` step 6 passes the pinned helper ID automatically.
node scripts/adopt/adopt.mjs backup-verify --backup-dir /path/to/backup \
  --helper-image molecule-helper:bundled

# 2b. Ownership migration, BEFORE adopt: adopt reads database
#     evidence as the helper/engine UID, which cannot open a legacy
#     root-owned 0700/0600 data volume. Enumerate first (root
#     read-only one-off), review known vs unknown, then --apply
#     (chowns the data dir itself 0700 + known files 0600 to the
#     engine UID; unknown files are never chowned and --apply
#     refuses until they are reviewed / --acknowledge-unknown).
node scripts/adopt/adopt.mjs ownership --project-dir /path/to/project
node scripts/adopt/adopt.mjs ownership --project-dir /path/to/project --apply

# 3. Adopt (asks before each mutating step; --yes to pre-confirm).
node scripts/adopt/adopt.mjs adopt \
  --project-dir /path/to/project \
  --commit <deployed-commit> \
  --sentinel-dir /var/lib/docker/molecule-sentinel \
  --backup-dir /path/to/backup \
  --apply --apply-env \
  --record-out /path/to/adoption-record.json \
  --bundle-out /path/to/key-bundle.json

# 4. The one planned recreate + acceptance verification.
node scripts/adopt/adopt.mjs adopt ... --recreate
#    or manually:
docker compose -f docker-compose.web.yml --profile updater up -d
node scripts/adopt/adopt.mjs verify \
  --project-dir /path/to/project \
  --record /path/to/adoption-record.json \
  --health-url http://127.0.0.1:<port>/health
```

What `adopt` does, in D10 order:

1. Records deployed truth (tier above), exact image/container IDs,
   Compose project and directory. Refuses if any adoption evidence
   already exists (marker/journal/keys/gate/attestation) — that is
   re-adoption/recovery, never fresh adoption.
2. Tags the running image `molecule-web:<commit12>`, `current` and
   `previous`, all verified against the exact image ID. No container
   is recreated by tagging.
3. Seeds the repo volume: canonical clone checked out at the deployed
   commit, clean tree verified.
4. Loads the trusted helper from `/opt/helper.tar` via the Docker API
   and pins its exact ID. Generates the keypair, marker, journal
   genesis, encrypted key bundle and first signed attestation
   (`attestationSeq` 1, gate absent) inside a one-off updater
   container mounting only keys/control/journal, using the sidecar
   library (`scripts/updater/lib/*`). It re-reads and verifies its own
   marker + attestation against the journal chain before completing.
   **Store the bundle offline and the passphrase separately**
   (password manager / vault) — never together, never in the project
   directory, `.env`, or journal. The passphrase is shown once and
   written nowhere.
5. Compose edits: printed as a diff; written only with `--apply`
   (backup kept alongside). Your port override belongs in
   `docker-compose.override.yml` (operator-owned; never edited).
   Operator `.env` keys (`MOLECULE_HELPER_IMAGE_ID`,
   `MOLECULE_PROJECT_DIR`, `MOLECULE_SENTINEL_DIR`,
   `DOCKER_SOCKET_GID`) are written only with `--apply-env`.
   `DOCKER_SOCKET_GID` is the GID that owns the Docker socket
   itself, stat'ed by adoption (symlinks followed) — never
   `getent group docker`: the owning group need not be named
   "docker" (live host: socket gid 992, no docker group; omitting
   the key left the compose 999 placeholder and the sidecar got
   EACCES on the socket). Adoption fails closed if the socket
   cannot be stat'ed, and `verify` proves the sidecar's
   `group_add` contains that GID. The sentinel is bind-mounted
   read-only at its identical host path
   (`${MOLECULE_SENTINEL_DIR:-/var/lib/molecule-sentinel}` on both
   sides, `MOLECULE_DAEMON_SENTINEL_DIR` pointing at the same
   value); `verify` checks the mirrored mount and statvfs at that
   path — a fixed `/sentinel`/`/daemon-sentinel` target is not
   where anything looks. The
   sidecar itself writes only its two managed keys
   (`MOLECULE_IMAGE`, `MOLECULE_START_MAINTENANCE`). No update secret
   is added anywhere.
6. Backup verification (above). Claims stay separate: file
   inventory (host hashes), database integrity (helper-image
   `sqlite3` integrity/foreign-key pragmas on a scratch copy of
   db+wal+shm+dek, chowned to the engine UID — the backup itself is
   never mounted or modified, and the host needs no `sqlite3`),
   `dek.key` format, and engine `--verify-db` on the copy.
   `--verify-db` alone is never claimed to verify the whole volume.
   Note: if the engine exposes no key-load CLI, `dek.key`
   correspondence to the backed-up database is format-checked only
   and reported as such — a recorded gap, not a silent pass.
7. Path-mirroring proof: host-rendered vs sidecar-rendered
   `docker compose config --format json` must match semantically
   (canonicalized: key order, `bind` defaults and empty build args
   normalized across Compose versions; host shell env scrubbed of
   build/.env-managed variables so both sides read the project
   `.env`), or adoption fails closed before any recreate. Every
   compose invocation in adoption and the sidecar lists
   `docker-compose.override.yml` explicitly after the base file
   when present — an explicit `-f` disables Compose's automatic
   override loading, so omitting it would silently drop operator
   overrides (e.g. the published port). Adoption records the list
   in the compose context and as `MOLECULE_COMPOSE_FILES` in `.env`.
8. One planned recreate (`--recreate`), then `verify`: containers
   running, mount inventory exact (app has no socket/keys/journal,
   control RO), sidecar publishes no ports, marker/attestation
   present, gate absent, fingerprint matches the record, helper ID
   exact, sentinel `statvfs` readable, and the **mandatory live
   UID/GID mapping verification** — `SO_PEERCRED` peer UID 10002,
   socket GID/mode 0660/`molecule-rpc`, web UID cannot
   connect/traverse/read db/dek, wrong-UID fake listener rejected.
   Any failure = adapter unavailable, never configured-UID
   substitution. This privilege-boundary test is adoption acceptance,
   not deferred.

## Resuming after a post-Step-4 failure

If step 4 completed (keys, marker, journal genesis, bundle,
passphrase shown, first attestation) but a later step failed —
backup verification, mirror proof — or you stopped before the
recreate, do **not** re-run fresh adoption and do **not** clear the
updater volumes: that would destroy the only signing keys and
orphan the bundle/passphrase you already stored. Resume instead,
with the same arguments:

```sh
# Rebuild the updater image first if it predates this tool version
# (the resume read runs inside it), with the pinned CLI checksums.
docker compose -f docker-compose.web.yml --profile updater build molecule-updater

node scripts/adopt/adopt.mjs adopt --resume \
  --project-dir /path/to/project \
  --commit <deployed-commit> \
  --sentinel-dir /var/lib/docker/molecule-sentinel \
  --backup-dir /path/to/backup \
  --apply --apply-env --yes \
  --record-out /path/to/adoption-record.json
  # add --recreate to also take the planned interruption + verify
```

Resume re-reads and verifies the Step 4 state from the volumes
read-only (adoption record hash, marker, journal chain, bundle
record, attestation signature, key fingerprint), re-verifies the
image tags, then runs steps 5–8. It never regenerates keys, a
bundle, or a passphrase (`--bundle-out` is ignored with a note);
the operator record it writes carries `resumed: true` and the
original `adoptionCreatedAt`. If rebuilding the updater changed
the helper image ID, resume logs it, pins the new ID in `.env`,
and records both (`helperImageId` / `adoptionHelperImageId`).
Partial Step 4 evidence (e.g. keys but no marker) or a set update
gate is **not** resumable — that is recovery
(docs/docker-updater-recovery.md).

Ownership: the app entrypoint chowns only known paths (rpc dir,
data dir, `molecule.db{,-wal,-shm}`, `dek.key`) at recreate — but
adoption reads database evidence (schema version, instance_id) as
the helper/engine UID *before* any recreate, so a legacy root-owned
data volume must be migrated first (step 2b above). Enumeration
runs as a root read-only one-off (`--user 0:0`, volume `:ro`,
`--read-only`, no network, all capabilities dropped) because the
engine UID cannot even traverse a root-owned 0700 volume root to
list it. `--apply` chowns only the data dir itself (0700) and the
known files (0600) to the engine UID via root one-offs; unknown
files are reported, never chowned, and block `--apply` until
reviewed. If `adopt` still hits a permission error reading the
database, its error message points back at this step.

## Unavailable states (honest, never degraded)

The adapter is unavailable — check/prepare still work, "Update now"
disabled with the reason shown, manual path remains — when: the
socket is absent or fails startup checks; the sidecar is not running;
sentinel/project bind mounts cannot be established; UID/GID mapping
cannot be proven live; the helper image ID does not match the
adoption record; or disk preflight cannot measure the daemon
filesystem. The adapter never degrades into a weaker in-container
mechanism. Manual path: `git pull` + `docker compose up --build`,
operator-run.

## Old-image recreate: engine may stay down until promotion

Adopting a deployment whose running image predates the
UID-separation entrypoint (engine 10002 / web 10001) has a sharp
edge at the step-8 recreate: the recreated app still runs the
**old** image (`molecule-web:current` = the adopted image), which
does not know the new entrypoint contract, control/RPC volumes,
or internal RPC socket. The engine can therefore be down after
the recreate — health failing, `verify` UID/peer-cred checks
failing — and it only comes right when the first candidate update
promotes a new image carrying the UID-separation entrypoint.

**That update cannot be triggered while the engine is down.**
There is no sidecar CLI or operator endpoint that creates an
operation or an approval. The only trigger path is, with the
engine up:

1. UI Settings → Updates: check + prepare (engine
   `update.check`/`update.prepare` create the operation row and
   manifest, state `verifying`).
2. "Update now" → web-server `app.updateRun` → sidecar
   `POST /approval {operationId, candidateCommit, sessionToken}`
   (sidecar witnesses it via engine `auth.me` over the internal
   socket and checks the operation is `verifying` with a matching
   candidate), then sidecar `POST /run {operationId}`
   (`acceptRun` re-reads signed engine status and requires a
   valid, unexpired, unconsumed witnessed approval).

Every step needs the live engine (operation creation, `auth.me`,
signed status). With the engine down, `/approval` and `/run`
refuse — by design; the sidecar never invents approval evidence.
So: if the old-image recreate leaves the engine down, do not wait
for the sidecar to rescue it. Either the recreate must be planned
so the old image still serves (verify health + Updates tab before
ending the maintenance window), or the operator takes the manual
path (`git pull` + `docker compose up --build`, or restore the
pre-adoption compose/image) to get a new-entrypoint image running,
after which the normal Update-now path works. Treat
engine-down-after-recreate as a failed adoption acceptance, not a
state to update out of.

## After adoption

- Confirm the commit shown in Settings → Updates equals the deployed
  commit, data and first-admin intact, port binding unchanged.
- Run the rollback drills (docs/docker-updater-recovery.md) before
  unattended use.
- Keep the key bundle + passphrase stored separately, offline.

## Operator update-run (pre-`app.updateRun` images)

If the running web image predates `app.updateRun`, Update now fails
"Method not found" although check/prepare created a verifying
operation. From the host terminal (password hidden-prompted, never
logged; or `MOLECULE_ADMIN_USER`/`MOLECULE_ADMIN_PASSWORD` env):

    node scripts/adopt/adopt.mjs update-run --project-dir /home/end/molecule \
      --web-url http://127.0.0.1:7689

It logs in as Admin, verifies `update:admin`, runs `update.check`
first, and reuses a verifying operation only when its candidate
exactly matches the fresh check candidate — otherwise it prepares
a new operation, superseding the stale one (the engine cancels
older requested/fetching/verifying operations on a successful
prepare; a UI check is not required first). It then posts sidecar `/approval` (live session token via
`docker exec` stdin; sidecar has no published port) then `/run`,
polling status. If the pre-adapter engine cannot be witnessed (no
`/rpc/engine.sock`/nonce echo), re-run with `--bootstrap`: documented
manual promotion — checkout must equal candidate, candidate image
built/tagged, app stopped, data volume backed up, ownership
migrated to 10002, compose **force-recreate** with override and
`MOLECULE_IMAGE=<candidate tag>` written to `.env` (retagging
`:current` alone restarts the old container on the old image ID —
live health-timeout root cause), health poll with progress,
candidate logs captured before rollback to
`molecule-web:previous` + root ownership on failure. Build and
compose output stream live. On health pass bootstrap completes the
promotion through the sidecar `/operator/bootstrap-promoted`
endpoint (record `promoted` outcome + fresh `gateState: absent`
attestation on fresh DB evidence, witnessed by the pre-promotion
Admin session) — health alone leaves the candidate gated-inconsistent
(attestation schema/operation lag) and sign-in refused
(`MAINTENANCE_MODE`, `auth.login` is a write). If a prior bootstrap
already promoted without re-attesting (sign-in gated), rebuild +
recreate the updater image, then re-run `update-run --bootstrap`:
login failure with `MAINTENANCE_MODE` triggers the same operator
recovery endpoint (acknowledged, internal-only via `docker exec`),
then login is retried. If login is **still** gated after a valid
`gateState: absent` attestation, the running engine predates a
gate-evaluate fix (live 2026-12-07: candidate `72aff1f` required
marker `deploymentId` == database `instance_id`, distinct UUIDs;
attestationSeq 2 + restart could never ungate it — there is no
gate file to delete, and deleting one would not help). Pull newer
main, re-run `update-run --bootstrap`, confirm the attestation,
then confirm bootstrap-promoting checkout HEAD over the gated
candidate (backup, force-recreate, health poll, rollback to the
adapter-era previous image with engine ownership restored); the
terminal operation is re-attested on fresh DB evidence
(`reattestOnly`) and login retried. Subsequent updates use the UI
button normally.

If a GUI update rolls back but sign-in stays gated with the gate
file present (consistent-gated terminal operation — live
2026-12-07 `e33781b`), do **not** delete the gate file. Rebuild +
recreate the updater from current main, then re-run
`update-run --bootstrap` (or `--bootstrap --reattest-deployed`):
gated login triggers the sidecar terminal-gate reconcile
(`/operator/reconcile-terminal-gate`), which verifies fresh DB
evidence + journal terminal + running previous-release commit,
runs the fresh two-phase gate clear (a DB `recovery` state clears
only with that running-release proof, attesting `recovery` as the
DB shows), resets `MOLECULE_START_MAINTENANCE=0`, recreates the
app ungated, and login is retried. A non-terminal operation with
no conclusive journal terminal is refused — the gate stays set.
