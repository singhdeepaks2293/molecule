// Pinned Compose CLI driver + definition snapshot (plan D3).
// Every invocation is an argv array built from the recorded invocation
// context only, with a pinned environment. The snapshot bundle (file
// contents, rendered output, consumed env values) is encrypted at
// rest with the snapshot key; the journal records hashes only.
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import { canonicalJSON, sha256hex } from './canonical.mjs';
import { encryptWithSnapshotKey, decryptWithSnapshotKey } from './keybundle.mjs';

// Captured output is tail-capped per stream: a build/clone can emit
// unbounded logs and must not OOM the sidecar. Callers that parse
// full stdout (compose config render) pass a larger explicit cap.
// Truncation is reported, never silent.
export const RUN_ARGV_MAX_OUTPUT_BYTES = 1024 * 1024;
export function runArgv(argv, { cwd = null, env = null, timeoutMs = 180000, input = null, onLine = null,
                                maxOutputBytes = RUN_ARGV_MAX_OUTPUT_BYTES } = {}) {
  return new Promise((resolve, reject) => {
    const child = spawn(argv[0], argv.slice(1), {
      cwd: cwd || undefined,
      env: env || process.env,
      stdio: ['pipe', 'pipe', 'pipe'],
    });
    let stdout = '', stderr = '';
    let stdoutDropped = 0, stderrDropped = 0;
    const appendTail = (current, text) => {
      const joined = current + text;
      if (joined.length <= maxOutputBytes) return [joined, 0];
      return [joined.slice(joined.length - maxOutputBytes),
        joined.length - maxOutputBytes];
    };
    // Live line streaming for GUI progress (#35): split on \n and
    // \r (build progress redraws), emit complete lines as they
    // arrive; a trailing partial line flushes on close.
    let lineBuf = '';
    const feed = (text) => {
      if (!onLine) return;
      lineBuf += text;
      // A single unterminated line must not grow unbounded either.
      if (lineBuf.length > 65536) lineBuf = lineBuf.slice(-65536);
      const parts = lineBuf.split(/\r\n|\r|\n/);
      lineBuf = parts.pop();
      for (const line of parts) { try { onLine(line); } catch { /* log sink never breaks the command */ } }
    };
    const timer = setTimeout(() => {
      child.kill('SIGKILL');
      reject(new Error(`command timed out after ${timeoutMs}ms: ${argv[0]} ${argv.slice(1, 4).join(' ')}...`));
    }, timeoutMs);
    child.stdout.on('data', (d) => {
      const [tail, dropped] = appendTail(stdout, String(d));
      stdout = tail; stdoutDropped += dropped; feed(String(d));
    });
    child.stderr.on('data', (d) => {
      const [tail, dropped] = appendTail(stderr, String(d));
      stderr = tail; stderrDropped += dropped; feed(String(d));
    });
    child.on('error', (e) => { clearTimeout(timer); reject(e); });
    child.on('close', (code) => {
      clearTimeout(timer);
      if (onLine && lineBuf) { try { onLine(lineBuf); } catch { /* ignore */ } }
      resolve({ code, stdout, stderr,
        ...(stdoutDropped ? { stdoutTruncated: true, stdoutDroppedBytes: stdoutDropped } : {}),
        ...(stderrDropped ? { stderrTruncated: true, stderrDroppedBytes: stderrDropped } : {}) });
    });
    if (input !== null) child.stdin.write(input);
    child.stdin.end();
  });
}

export async function runArgvChecked(argv, opts = {}) {
  const r = await runArgv(argv, opts);
  if (r.code !== 0) {
    throw new Error(`command failed (${r.code}): ${argv.join(' ')}\n${r.stderr.slice(0, 2000)}`);
  }
  return r;
}

// Invocation context recorded at adoption: exact -f list/order,
// project directory/name, --env-file list, profiles, consumed env.
// dockerBin/composeBin: the sidecar image bundles the pinned Compose
// CLI (which includes the docker CLI); argv-only, never a shell.
export class ComposeDriver {
  constructor({
    projectName, projectDirectory, composeFiles = [], envFiles = [],
    profiles = [], pinnedEnv = {}, dockerBin = 'docker', service = 'molecule-web',
    runner = runArgvChecked,
  }) {
    this.projectName = projectName;
    this.projectDirectory = projectDirectory;
    this.composeFiles = composeFiles;
    this.envFiles = envFiles;
    this.profiles = profiles;
    this.pinnedEnv = pinnedEnv;
    this.dockerBin = dockerBin;
    this.service = service;
    this.runner = runner;
  }

  baseArgv() {
    const argv = [this.dockerBin, 'compose',
      '--project-name', this.projectName,
      '--project-directory', this.projectDirectory];
    for (const f of this.composeFiles) argv.push('-f', f);
    for (const f of this.envFiles) argv.push('--env-file', f);
    for (const p of this.profiles) argv.push('--profile', p);
    return argv;
  }
  env() {
    // Pinned environment: only recorded variables + PATH/HOME basics.
    return {
      PATH: process.env.PATH || '/usr/local/bin:/usr/bin:/bin',
      HOME: process.env.HOME || '/tmp',
      COMPOSE_PROJECT_NAME: this.projectName,
      ...this.pinnedEnv,
    };
  }
  async compose(args, opts = {}) {
    return this.runner([...this.baseArgv(), ...args],
      { cwd: this.projectDirectory, env: this.env(), ...opts });
  }
  async version() {
    const r = await this.runner([this.dockerBin, 'compose', 'version', '--short'],
      { env: this.env(), timeoutMs: 180000 });
    return r.stdout.trim();
  }
  async renderConfig() {
    const r = await this.compose(['config'],
      { timeoutMs: 180000, maxOutputBytes: 8 * 1024 * 1024 });
    if (r.stdoutTruncated) {
      throw new Error('compose config render exceeded output cap; refusing truncated snapshot/drift input');
    }
    return r.stdout;
  }
  async stopService(graceSec = 30) {
    return this.compose(['stop', '-t', String(graceSec), this.service],
      { timeoutMs: Math.max(180000, (graceSec + 120) * 1000) });
  }
  async upService() {
    // Images are built/verified/tagged by the orchestrator before any
    // up: compose must never build or pull a substitute at start time
    // (rollback in particular must start the exact deployed image).
    return this.compose(['up', '-d', '--no-deps', '--no-build', '--pull', 'never', this.service],
      { timeoutMs: 300000 });
  }
  // Candidate build via the bundled docker CLI (argv only). Build args
  // carry commit/version only — never a credential.
  // No --progress flag: the legacy builder rejects it (exit 125) and
  // already streams plain step output; BuildKit gets plain progress
  // via BUILDKIT_PROGRESS, which the legacy builder ignores.
  async buildCandidate({ checkoutDir, candidateCommit, version = null, timeoutMs = 30 * 60 * 1000, onLine = null }) {
    const tag = `molecule-web:${candidateCommit.slice(0, 12)}`;
    const argv = [this.dockerBin, 'build',
      '-f', 'Dockerfile.web',
      '--build-arg', `MOLECULE_COMMIT=${candidateCommit}`];
    if (version) argv.push('--build-arg', `MOLECULE_VERSION=${version}`);
    argv.push('--label', 'molecule.update.managed=true',
      '--label', `org.opencontainers.image.revision=${candidateCommit}`,
      '-t', tag, '.');
    const env = { ...this.env(), BUILDKIT_PROGRESS: 'plain' };
    const r = await this.runner(argv, { cwd: checkoutDir, env, timeoutMs, onLine });
    return { tag, outputTail: r.stdout.slice(-2000) };
  }

  contextRecord() {
    return {
      projectName: this.projectName,
      projectDirectory: this.projectDirectory,
      composeFiles: this.composeFiles,
      envFiles: this.envFiles,
      profiles: this.profiles,
      pinnedEnvNames: Object.keys(this.pinnedEnv).sort(),
      service: this.service,
    };
  }
}

// Snapshot: plaintext bundle encrypted with the snapshot key; journal
// gets ciphertext hash + plaintext hashes, never resolved secrets.
export function buildSnapshot({ driver, renderedConfig, managedEnv, deployedImageRef,
                                deployedImageId, volumeNames = [], daemonIdentity = null,
                                snapshotKey, operationId = null }) {
  const files = (driver.composeFiles || []).map((f) => {
    const content = fs.existsSync(f) ? fs.readFileSync(f, 'utf8') : null;
    return { path: f, sha256: content === null ? null : sha256hex(content), content };
  });
  const plaintext = {
    context: driver.contextRecord(),
    pinnedEnv: driver.pinnedEnv || {}, // values only inside the encrypted bundle
    files,
    renderedConfig,
    renderedConfigHash: sha256hex(renderedConfig),
    managedEnv, deployedImageRef, deployedImageId, volumeNames, daemonIdentity,
  };
  const envelope = encryptWithSnapshotKey(snapshotKey,
    Buffer.from(canonicalJSON(plaintext), 'utf8'),
    { kind: 'compose-snapshot', operationId });
  return {
    envelope,
    ciphertextHash: sha256hex(canonicalJSON(envelope)),
    renderedConfigHash: plaintext.renderedConfigHash,
    fileHashes: files.map(({ path: p, sha256 }) => ({ path: p, sha256 })),
  };
}
export function openSnapshot(snapshotKey, envelope) {
  return JSON.parse(decryptWithSnapshotKey(snapshotKey, envelope).toString('utf8'));
}

// Drift: re-render and compare against the snapshot, allowing only
// the managed .env keys the sidecar itself set (rendered image ref /
// maintenance env may differ by exactly those values).
export function checkDrift(snapshotPlaintext, currentRendered, { allowedImageRefs = [] } = {}) {
  const normalize = (text) => {
    let out = text;
    for (const ref of allowedImageRefs) out = out.split(ref).join('<managed-image>');
    out = out.replace(/MOLECULE_START_MAINTENANCE[:=]\s*"?[01]"?/g, 'MOLECULE_START_MAINTENANCE=<managed>');
    out = out.replace(/image:\s*molecule-web:[^\s]+/g, 'image: <managed-image>');
    // Managed image ref may also surface in env/labels of the render.
    out = out.replace(/molecule-web:[A-Za-z0-9][A-Za-z0-9._-]*/g, 'molecule-web:<managed-image>');
    return out;
  };
  const a = normalize(snapshotPlaintext.renderedConfig);
  const b = normalize(currentRendered);
  return { drift: a !== b, snapshotHash: sha256hex(a), currentHash: sha256hex(b) };
}

export function normalizedRenderedHash(rendered) {
  return checkDrift({ renderedConfig: rendered }, rendered).snapshotHash;
}

export function renderedReferencesManagedImage(rendered) {
  // After interpolation the rendered config shows the resolved image;
  // the source files must reference the managed variable (checked at
  // adoption / snapshot time against file contents).
  return /image:\s*\S*molecule-web:/.test(rendered);
}
export function composeFilesReferenceManagedVar(fileContents) {
  return fileContents.some((c) => c && c.includes('${MOLECULE_IMAGE'));
}
