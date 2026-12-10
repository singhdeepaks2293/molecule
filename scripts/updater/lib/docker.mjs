// Docker Engine API client over the Unix socket (plan D1/D3/D5).
// Inspection + trusted-helper one-offs only: app-container lifecycle
// is Compose's job (compose.mjs), candidate-image one-offs do not
// exist. Every one-off spec is audited before creation: exact helper
// image ID, network none, read-only rootfs, cap_drop ALL,
// no-new-privileges, no published ports, no socket/keys/journal mounts.
import http from 'node:http';

export class DockerError extends Error {
  constructor(message, status = null, { timeout = false } = {}) {
    super(message); this.status = status; this.timeout = timeout;
  }
}

// Container create can stall well past the generic 30s API timeout
// when the daemon is busy right after a candidate image build
// (live #80: POST /containers/create for the self-swap helper timed
// out after the build). Creates get 3 minutes; callers that create
// named containers must still reconcile by name on timeout, because
// a timed-out create may have succeeded daemon-side.
export const CONTAINER_CREATE_TIMEOUT_MS = 180000;

// Lifecycle mutations (stop/start/remove/rename/kill) stall the
// same way under a busy daemon (live #80: POST
// /containers/<old>/stop?t=30 timed out after 30000ms during
// self-swap stop-old, forcing a rollback into operator-recovery
// even though the stop itself was proceeding daemon-side). They
// get the same 3 minutes, and a timeout is reconciled by polling
// inspect until the desired state is proven — a timed-out
// mutation may have succeeded daemon-side, so timeout alone is
// never treated as failure when reality shows the target state.
export const CONTAINER_LIFECYCLE_TIMEOUT_MS = 180000;

// After a lifecycle timeout, how long to poll inspect for the
// desired state before giving up (#80 P1: the old 60s verify
// window expired under the same busy daemon that stalled the
// mutation, surfacing a timeout for a mutation that was still
// landing daemon-side). Matches the 180s lifecycle budget; each
// inspect attempt is capped at 30s/remaining (see lifecycle())
// so no single inspect can overshoot this window.
export const LIFECYCLE_VERIFY_TIMEOUT_MS = 180000;

// Generic API calls (inspect/list/tag/delete/prune/logs) stall the
// same way under a busy daemon (#80 audit: every remaining 30s
// budget in the update path was a live failure waiting to happen).
// Polling callers cap each attempt by their remaining deadline so
// a long generic budget can never overshoot a health deadline.
export const DOCKER_API_TIMEOUT_MS = 180000;

export const FORBIDDEN_ONEOFF_MOUNTS = [
  '/var/run/docker.sock', '/keys', '/journal', '/control', '/build', '/rpc',
];

export function auditHelperSpec(spec, { helperImageId }) {
  const problems = [];
  if (!helperImageId || spec.Image !== helperImageId) {
    problems.push(`one-off image must be the exact pinned helper image ID (${helperImageId}), got ${spec.Image}`);
  }
  if (spec.User !== HELPER_USER) problems.push(`one-off user must be engine ${HELPER_USER}, got ${spec.User}`);
  const host = spec.HostConfig || {};
  if (host.NetworkMode !== 'none') problems.push('one-off network must be none');
  if (host.ReadonlyRootfs !== true) problems.push('one-off rootfs must be read-only');
  if (!(host.CapDrop || []).includes('ALL')) problems.push('one-off must cap_drop ALL');
  if (!(host.SecurityOpt || []).includes('no-new-privileges:true')) {
    problems.push('one-off must set no-new-privileges');
  }
  if (host.PortBindings && Object.keys(host.PortBindings).length) {
    problems.push('one-off must publish no ports');
  }
  if (host.Privileged) problems.push('one-off must not be privileged');
  for (const mount of host.Mounts || []) {
    const src = mount.Source || '';
    const dst = mount.Target || '';
    for (const bad of FORBIDDEN_ONEOFF_MOUNTS) {
      if (src === bad || dst === bad || src.endsWith(bad)) {
        problems.push(`one-off must not mount ${bad}`);
      }
    }
    if (/docker\.sock/.test(src)) problems.push('one-off must not mount the Docker socket');
  }
  for (const bind of host.Binds || []) {
    if (/docker\.sock/.test(bind)) problems.push('one-off must not bind the Docker socket');
  }
  if (problems.length) throw new DockerError('helper one-off audit failed: ' + problems.join('; '));
  return true;
}

// Engine UID:GID — data volume is 10002:10002 mode 0700 after
// ownership migration; explicit, never image-default-dependent.
export const HELPER_USER = '10002:10003';

export function helperSpec({ helperImageId, cmd, mounts = [], labels = {}, env = [], entrypoint = null }) {
  return {
    Image: helperImageId,
    User: HELPER_USER,
    ...(entrypoint ? { Entrypoint: entrypoint } : {}),
    Cmd: cmd,
    Env: env,
    Labels: { 'molecule.update.managed': 'true', 'molecule.update.helper': 'true', ...labels },
    HostConfig: {
      NetworkMode: 'none',
      ReadonlyRootfs: true,
      CapDrop: ['ALL'],
      SecurityOpt: ['no-new-privileges:true'],
      Mounts: mounts,
      Tmpfs: { '/tmp': 'rw,noexec,nosuid,size=64m' },
    },
  };
}

// Docker multiplexed log stream: 8-byte frame headers
// [stream,0,0,0,len32be]. Strip them; plain text passes through.
export function demuxDockerLogs(buf) {
  if (!buf || !buf.length) return '';
  if (!Buffer.isBuffer(buf)) return String(buf);
  const out = [];
  let off = 0;
  while (off + 8 <= buf.length && (buf[off] === 1 || buf[off] === 2)
      && buf[off + 1] === 0 && buf[off + 2] === 0 && buf[off + 3] === 0) {
    const len = buf.readUInt32BE(off + 4);
    if (off + 8 + len > buf.length) break;
    out.push(buf.subarray(off + 8, off + 8 + len).toString('utf8'));
    off += 8 + len;
  }
  return out.length && off === buf.length ? out.join('') : buf.toString('utf8');
}

export class DockerClient {
  constructor({ socketPath = '/var/run/docker.sock', timeoutMs = DOCKER_API_TIMEOUT_MS, transport = null,
                lifecycleVerifyMs = LIFECYCLE_VERIFY_TIMEOUT_MS, lifecyclePollMs = 2000,
                sleepFn = (ms) => new Promise((r) => setTimeout(r, ms)) } = {}) {
    this.socketPath = socketPath;
    this.timeoutMs = timeoutMs;
    this.transport = transport; // injectable for tests: async (method, path, body) => {status, json, text}
    // After a lifecycle timeout, how long to poll inspect for the
    // desired state before giving up and surfacing the timeout.
    this.lifecycleVerifyMs = lifecycleVerifyMs;
    this.lifecyclePollMs = lifecyclePollMs;
    this.sleepFn = sleepFn;
  }

  async request(method, apiPath, body = null, { timeoutMs = this.timeoutMs } = {}) {
    if (this.transport) {
      const r = await this.transport(method, apiPath, body, { timeoutMs });
      if (r.status >= 400) throw new DockerError(`Docker API ${method} ${apiPath} -> ${r.status}: ${r.text || ''}`, r.status);
      return r.json ?? null;
    }
    return new Promise((resolve, reject) => {
      const payload = body === null ? null : JSON.stringify(body);
      const req = http.request({
        socketPath: this.socketPath, path: apiPath, method,
        headers: payload ? { 'Content-Type': 'application/json', 'Content-Length': Buffer.byteLength(payload) } : {},
        timeout: timeoutMs,
      }, (res) => {
        const chunks = [];
        res.on('data', (c) => chunks.push(c));
        res.on('end', () => {
          const text = Buffer.concat(chunks).toString('utf8');
          if (res.statusCode >= 400) {
            reject(new DockerError(`Docker API ${method} ${apiPath} -> ${res.statusCode}: ${text.slice(0, 500)}`, res.statusCode));
            return;
          }
          if (!text) { resolve(null); return; }
          try { resolve(JSON.parse(text)); } catch { resolve(text); }
        });
      });
      req.on('timeout', () => req.destroy(new DockerError(
        `Docker API ${method} ${apiPath} timed out after ${timeoutMs}ms`, null, { timeout: true })));
      req.on('error', reject);
      if (payload) req.write(payload);
      req.end();
    });
  }

  ping() { return this.request('GET', '/_ping'); }
  // Load the bundled trusted-helper image tar (POST /images/load).
  async loadImageTar(tarBuffer) {
    if (this.transport) {
      const r = await this.transport('POST', '/images/load', tarBuffer);
      if (r.status >= 400) throw new DockerError(`image load -> ${r.status}`, r.status);
      return r.json ?? r.text;
    }
    return new Promise((resolve, reject) => {
      const req = http.request({
        socketPath: this.socketPath, path: '/images/load', method: 'POST',
        headers: { 'Content-Type': 'application/x-tar', 'Content-Length': tarBuffer.length },
        timeout: 300000,
      }, (res) => {
        const chunks = [];
        res.on('data', (c) => chunks.push(c));
        res.on('end', () => {
          const text = Buffer.concat(chunks).toString('utf8');
          if (res.statusCode >= 400) reject(new DockerError(`image load -> ${res.statusCode}: ${text.slice(0, 500)}`, res.statusCode));
          else resolve(text);
        });
      });
      req.on('error', reject);
      req.write(tarBuffer);
      req.end();
    });
  }
  version() { return this.request('GET', '/version'); }
  info() { return this.request('GET', '/info'); }
  systemDf() { return this.request('GET', '/system/df'); } // usage metadata only, never free space

  async inspectImage(ref, { timeoutMs = this.timeoutMs } = {}) {
    try { return await this.request('GET', `/images/${encodeURIComponent(ref)}/json`, null, { timeoutMs }); }
    catch (e) { if (e.status === 404) return null; throw e; }
  }
  async imageIdOf(ref, opts = {}) {
    const img = await this.inspectImage(ref, opts);
    return img ? img.Id : null;
  }
  // Tag -> exact ID verification (D5): a moved tag is drift.
  async verifyTagResolvesTo(ref, expectedId) {
    const id = await this.imageIdOf(ref);
    if (id !== expectedId) {
      throw new DockerError(`image reference ${ref} resolves to ${id}, expected exact ID ${expectedId} (tag drift)`);
    }
    return id;
  }
  // Tag/delete are idempotent: a timeout may mean the daemon
  // applied it and the response was lost. Verify reality before
  // failing (tag resolves to exact ID / image gone).
  async tagImage(id, repo, tag) {
    try {
      return await this.request('POST', `/images/${encodeURIComponent(id)}/tag?repo=${encodeURIComponent(repo)}&tag=${encodeURIComponent(tag)}`);
    } catch (e) {
      if (!(e.timeout || /timed out/i.test(e.message || ''))) throw e;
      const resolved = await this.imageIdOf(`${repo}:${tag}`).catch(() => null);
      if (resolved === id) return null;
      throw e;
    }
  }
  async deleteImage(id) { // exact ID only, never by tag/broad membership
    try {
      return await this.request('DELETE', `/images/${encodeURIComponent(id)}?force=false&noprune=false`);
    } catch (e) {
      if (e.status === 404) return null; // already gone: idempotent
      if (!(e.timeout || /timed out/i.test(e.message || ''))) throw e;
      const img = await this.inspectImage(id).catch(() => undefined);
      if (img === null) return null;
      throw e;
    }
  }
  // Build-cache prune only (POST /build/prune, `docker builder
  // prune`): removes builder cache records, never tagged images,
  // containers, or volumes. Candidate/deployed image layers stay.
  // Used by the orchestrator when a disk preflight fails, so cache
  // the candidate build just wrote cannot fail its own update
  // (live #35: build consumed ~4G cache, post-build free 1.08G).
  pruneBuildCache() {
    // Cache prune on a busy daemon can run minutes; 5m budget.
    return this.request('POST', '/build/prune?all=true', null, { timeoutMs: 300000 });
  }

  inspectContainer(id, { timeoutMs = this.timeoutMs } = {}) {
    return this.request('GET', `/containers/${encodeURIComponent(id)}/json`, null, { timeoutMs });
  }

  // Lifecycle mutation with timeout reconciliation: run the call
  // with the lifecycle timeout; on timeout (or 409, e.g. removal
  // already in progress) poll inspect for up to lifecycleVerifyMs
  // (180s, #80 P1) until `verify(inspectOrNull)` proves the
  // desired state (null = container gone). Each inspect attempt
  // is capped at min(30s, remaining window) — the generic 180s
  // API budget would otherwise let one stalled inspect overshoot
  // the whole verify window. Proven state resolves idempotently;
  // unproven state rethrows the original error — reality, not the
  // lost response, decides.
  async lifecycle(id, method, apiPath, verify, { timeoutMs = CONTAINER_LIFECYCLE_TIMEOUT_MS } = {}) {
    try {
      return await this.request(method, apiPath, null, { timeoutMs });
    } catch (e) {
      if (!(e.timeout || /timed out/i.test(e.message || '') || e.status === 409)) throw e;
      const deadline = Date.now() + this.lifecycleVerifyMs;
      for (;;) {
        const remainingMs = deadline - Date.now();
        if (remainingMs <= 0) throw e;
        let inspected = null; let gone = false;
        try {
          inspected = await this.inspectContainer(id,
            { timeoutMs: Math.min(30000, remainingMs) });
        } catch (ie) { if (ie.status === 404) gone = true; /* else daemon busy: keep polling */ }
        if ((gone || inspected) && verify(gone ? null : inspected)) {
          return gone ? null : inspected;
        }
        const remainingAfterMs = deadline - Date.now();
        if (remainingAfterMs <= 0) throw e;
        if (this.lifecyclePollMs) {
          await this.sleepFn(Math.min(this.lifecyclePollMs, remainingAfterMs));
        }
      }
    }
  }
  renameContainer(id, name) {
    return this.lifecycle(id, 'POST',
      `/containers/${encodeURIComponent(id)}/rename?name=${encodeURIComponent(name)}`,
      (c) => !!c && (c.Name || '').replace(/^\//, '') === name);
  }
  createContainer(name, spec, { timeoutMs = CONTAINER_CREATE_TIMEOUT_MS } = {}) {
    return this.request('POST', `/containers/create?name=${encodeURIComponent(name)}`, spec, { timeoutMs });
  }
  listImages({ dangling = false, timeoutMs = this.timeoutMs } = {}) {
    const q = dangling ? `?filters=${encodeURIComponent(JSON.stringify({ dangling: ['true'] }))}` : '';
    return this.request('GET', `/images/json${q}`, null, { timeoutMs });
  }
  listContainers({ all = true, filters = null, timeoutMs = this.timeoutMs } = {}) {
    const q = new URLSearchParams({ all: String(all) });
    if (filters) q.set('filters', JSON.stringify(filters));
    return this.request('GET', `/containers/json?${q}`, null, { timeoutMs });
  }
  async findAppContainer(projectName, service = 'molecule-web', { timeoutMs = this.timeoutMs } = {}) {
    const list = await this.listContainers({
      filters: { label: [`com.docker.compose.project=${projectName}`, `com.docker.compose.service=${service}`] },
      timeoutMs,
    });
    if (!list || list.length === 0) return null;
    if (list.length > 1) throw new DockerError(`multiple app containers for ${projectName}/${service}`);
    return this.inspectContainer(list[0].Id, { timeoutMs });
  }
  // Assert no other running container mounts the data volume RW.
  // Inspect each container (list Mounts can be truncated); an
  // inspect failure refuses. Bind mounts of the same host data
  // under another name stay invisible to Docker metadata
  // (accepted residual; the named volume is the managed identity).
  async assertSoleDataWriter(dataVolumeName, allowedContainerId = null) {
    const list = await this.listContainers({ all: false });
    if (!Array.isArray(list)) {
      throw new DockerError('sole-data-writer check: container list unavailable; refusing');
    }
    const writers = [];
    for (const c of list) {
      let mounts = c.Mounts || [];
      const inspected = await this.inspectContainer(c.Id).catch((e) => {
        throw new DockerError(`sole-data-writer check cannot inspect ${c.Id} (${e.message}); refusing`);
      });
      if (inspected?.Mounts) mounts = inspected.Mounts;
      if (inspected?.State && !inspected.State.Running) continue;
      if (mounts.some((m) => m.Name === dataVolumeName && m.RW)) writers.push(c.Id);
    }
    const others = writers.filter((id) => id !== allowedContainerId);
    if (others.length) {
      throw new DockerError(`data volume ${dataVolumeName} also mounted RW by container(s) ${others.join(',')}`);
    }
    return writers;
  }

  async createHelperOneOff(spec, { helperImageId, name = null }) {
    auditHelperSpec(spec, { helperImageId });
    const q = name ? `?name=${encodeURIComponent(name)}` : '';
    const created = await this.request('POST', `/containers/create${q}`, spec,
      { timeoutMs: CONTAINER_CREATE_TIMEOUT_MS });
    return created.Id;
  }
  // Update a container's restart policy in place (POST
  // /containers/{id}/update). Used to arm an adopted self-swap
  // helper created under the old RestartPolicy=no with the
  // unless-stopped policy before (re)starting it (#80 round 2).
  updateRestartPolicy(id, restartPolicy) {
    return this.request('POST', `/containers/${encodeURIComponent(id)}/update`,
      { RestartPolicy: restartPolicy });
  }
  startContainer(id) {
    return this.lifecycle(id, 'POST', `/containers/${encodeURIComponent(id)}/start`,
      (c) => !!c?.State?.Running);
  }
  waitContainer(id, timeoutMs = 600000) {
    return this.request('POST', `/containers/${encodeURIComponent(id)}/wait`, null,
      { timeoutMs: timeoutMs + 5000 });
  }
  async containerLogs(id) {
    const apiPath = `/containers/${encodeURIComponent(id)}/logs?stdout=1&stderr=1`;
    if (this.transport) {
      const raw = await this.request('GET', apiPath);
      return demuxDockerLogs(typeof raw === 'string' ? Buffer.from(raw, 'binary') : raw);
    }
    const buf = await new Promise((resolve, reject) => {
      const req = http.request({ socketPath: this.socketPath, path: apiPath, method: 'GET', timeout: this.timeoutMs }, (res) => {
        const chunks = [];
        res.on('data', (c) => chunks.push(c));
        res.on('end', () => (res.statusCode >= 400
          ? reject(new DockerError(`Docker API GET ${apiPath} -> ${res.statusCode}`, res.statusCode))
          : resolve(Buffer.concat(chunks))));
      });
      req.on('timeout', () => req.destroy(new DockerError(`Docker API GET ${apiPath} timed out after ${this.timeoutMs}ms`, null, { timeout: true })));
      req.on('error', reject);
      req.end();
    });
    return demuxDockerLogs(buf);
  }
  async removeContainer(id) {
    try {
      return await this.lifecycle(id, 'DELETE',
        `/containers/${encodeURIComponent(id)}?force=true&v=false`,
        (c) => c === null);
    } catch (e) {
      if (e.status === 404) return null; // already gone: idempotent
      throw e;
    }
  }
  stopContainer(id, graceSec = 30) {
    // The daemon waits out the grace period before killing, so the
    // API budget must cover grace + daemon stall, never less than
    // the lifecycle timeout.
    const timeoutMs = Math.max(CONTAINER_LIFECYCLE_TIMEOUT_MS, graceSec * 1000 + 60000);
    return this.lifecycle(id, 'POST',
      `/containers/${encodeURIComponent(id)}/stop?t=${graceSec}`,
      (c) => c === null || !c.State?.Running, { timeoutMs });
  }
  killContainer(id) {
    return this.lifecycle(id, 'POST', `/containers/${encodeURIComponent(id)}/kill`,
      (c) => c === null || !c.State?.Running);
  }

  // Run a trusted-helper one-off to completion; caller journals
  // intent/outcome around this with the exact container ID via onCreated.
  async runHelper({ helperImageId, cmd, mounts = [], labels = {}, env = [], name = null, onCreated = null, timeoutMs = 600000, entrypoint = null }) {
    const spec = helperSpec({ helperImageId, cmd, mounts, labels, env, entrypoint });
    const id = await this.createHelperOneOff(spec, { helperImageId, name });
    if (onCreated) await onCreated(id, spec);
    try {
      await this.startContainer(id);
      const wait = await this.waitContainer(id, timeoutMs);
      const logs = await this.containerLogs(id).catch(() => '');
      return { containerId: id, exitCode: wait?.StatusCode ?? null, logs };
    } finally {
      await this.removeContainer(id).catch(() => {});
    }
  }
}
