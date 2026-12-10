// Sidecar configuration from environment (mounts per plan D1).
// Defaults are the in-container paths; tests override every path.
import fs from 'node:fs';
import path from 'node:path';

// Exact -f list for the Compose driver. Adoption records it in
// MOLECULE_COMPOSE_FILES (base + operator override when present);
// explicit -f disables Compose's automatic override loading, so
// omitting docker-compose.override.yml would silently drop the
// operator's overrides (e.g. published port) from every update
// render/recreate. Fallback discovery covers deployments adopted
// before the variable was recorded: the project directory is
// bind-mounted at its host path, so existence checks are real.
export function discoverComposeFiles(env, exists = fs.existsSync) {
  const recorded = (env.MOLECULE_COMPOSE_FILES || '').split(':').filter(Boolean);
  if (recorded.length) return recorded;
  const dir = env.MOLECULE_PROJECT_DIR;
  if (!dir) return [];
  return ['docker-compose.web.yml', 'docker-compose.override.yml']
    .map((f) => path.join(dir, f))
    .filter((f) => exists(f));
}

// Compose project-prefixes named volumes (<project>_molecule-data);
// the logical name alone names a DIFFERENT, empty volume that Docker
// silently creates on first helper mount (live #35: db-evidence
// helper exit 1, /data/molecule.db absent). Explicit env wins;
// otherwise derive from the project name.
export function volumeName(explicit, projectName, logical) {
  if (explicit) return explicit;
  return projectName ? `${projectName}_${logical}` : logical;
}

export function loadConfig(env = process.env) {
  const num = (name, dflt) => (env[name] ? Number(env[name]) : dflt);
  const projectName = env.COMPOSE_PROJECT_NAME || env.MOLECULE_COMPOSE_PROJECT || null;
  return {
    production: env.MOLECULE_PRODUCTION === '1',
    // Mounts (D1 table)
    dockerSocket: env.MOLECULE_DOCKER_SOCKET || '/var/run/docker.sock',
    keysDir: env.MOLECULE_UPDATER_KEYS_DIR || '/keys',
    journalDir: env.MOLECULE_UPDATER_JOURNAL_DIR || '/journal',
    backupsDir: env.MOLECULE_UPDATER_BACKUPS_DIR || '/backups',
    controlDir: env.MOLECULE_UPDATER_CONTROL_DIR || '/control',
    buildDir: env.MOLECULE_UPDATER_BUILD_DIR || '/build',
    repoDir: env.MOLECULE_REPO_DIR || '/repo',
    projectDirectory: env.MOLECULE_PROJECT_DIR || null, // host-identical bind path
    sentinelDir: env.MOLECULE_DAEMON_SENTINEL_DIR || env.MOLECULE_SENTINEL_DIR || '/var/lib/molecule-sentinel',
    rpcSocket: env.MOLECULE_ENGINE_RPC_SOCKET || '/rpc/engine.sock',
    dataDir: env.MOLECULE_UPDATER_DATA_DIR || '/data', // RO mount in sidecar (D1)
    dataVolumeName: volumeName(env.MOLECULE_DATA_VOLUME, projectName, 'molecule-data'),
    backupsVolumeName: volumeName(env.MOLECULE_BACKUPS_VOLUME, projectName, 'molecule-updater-backups'),
    journalVolumeName: volumeName(env.MOLECULE_JOURNAL_VOLUME, projectName, 'molecule-updater-journal'),
    updaterImageId: env.MOLECULE_UPDATER_IMAGE_ID || null,
    updaterCommit: env.MOLECULE_UPDATER_COMMIT || null,
    // Deployment identity (adoption record mirrors these)
    projectName,
    composeFiles: discoverComposeFiles(env),
    envFiles: (env.MOLECULE_COMPOSE_ENV_FILES || '').split(':').filter(Boolean),
    profiles: ['updater'],
    service: env.MOLECULE_APP_SERVICE || 'molecule-web',
    helperImageId: env.MOLECULE_HELPER_IMAGE_ID || null, // exact ID, pinned at adoption
    helperTar: env.MOLECULE_HELPER_TAR || '/opt/helper.tar',
    helperMeta: env.MOLECULE_HELPER_META || '/opt/helper.json',
    expectedEngineUid: num('MOLECULE_ENGINE_UID', 10002),
    expectedRpcGid: num('MOLECULE_RPC_GID', 10003),
    sidecarUid: num('MOLECULE_UPDATER_UID', 10003),
    // Exact host operator uid that must own .env (adoption records
    // it; no 0644/other-readable fallback is ever acceptable).
    operatorUid: env.MOLECULE_OPERATOR_UID ? Number(env.MOLECULE_OPERATOR_UID) : null,
    // Internal HTTP endpoint (internal network only, no published port)
    httpHost: env.MOLECULE_UPDATER_HTTP_HOST || '0.0.0.0',
    httpPort: num('MOLECULE_UPDATER_HTTP_PORT', 8791),
    appHealthUrl: env.MOLECULE_APP_HEALTH_URL || 'http://molecule-web:8080/health',
    // Budgets / timeouts (D4; starting hypotheses to measure, Q9)
    buildTimeoutMs: num('MOLECULE_BUILD_TIMEOUT_MS', 30 * 60 * 1000),
    drainTimeoutMs: num('MOLECULE_DRAIN_TIMEOUT_MS', 5 * 60 * 1000),
    pollMs: num('MOLECULE_POLL_MS', 2000),
    // Health poll deadline (#80: 60s final-health expired under a
    // busy daemon/engine and stranded a healthy promotion in
    // operator recovery). Per-attempt probes stay short and retry
    // idempotently inside this window.
    healthTimeoutMs: num('MOLECULE_HEALTH_TIMEOUT_MS', 180000),
    periodicReconcileMs: num('MOLECULE_PERIODIC_RECONCILE_MS', 60000),
    // Bounded engine-socket readiness wait after candidate start
    // (peercred ENOENT/ECONNREFUSED retries; health deadline caps).
    engineSocketMaxAttempts: num('MOLECULE_ENGINE_SOCKET_MAX_ATTEMPTS', 60),
    rollbackStageWaitMs: num('MOLECULE_ROLLBACK_STAGE_WAIT_MS', 10000),
    rollbackStageMaxAttempts: num('MOLECULE_ROLLBACK_STAGE_MAX_ATTEMPTS', 5),
    layerCacheFactor: num('MOLECULE_LAYER_CACHE_FACTOR', 2),
    headroomBytes: num('MOLECULE_DISK_HEADROOM_BYTES', 1024 ** 3),
    journalWarnBytes: num('MOLECULE_JOURNAL_WARN_BYTES', 64 * 1024 * 1024),
    pythonBin: env.MOLECULE_PYTHON_BIN || 'python3',
    sqliteBin: env.MOLECULE_SQLITE_BIN || 'sqlite3',
    dockerBin: env.MOLECULE_DOCKER_BIN || 'docker',
    env,
  };
}

export const journalFile = (cfg) => path.join(cfg.journalDir, 'journal.jsonl');
export const adoptionFile = (cfg) => path.join(cfg.journalDir, 'adoption.json');
export const sequenceFile = (cfg) => path.join(cfg.journalDir, 'rpc-sequences.json');
export const snapshotFile = (cfg, operationId) =>
  path.join(cfg.journalDir, `compose-snapshot-${operationId || 'adoption'}.json`);
export const envFilePath = (cfg) => path.join(cfg.projectDirectory, '.env');
