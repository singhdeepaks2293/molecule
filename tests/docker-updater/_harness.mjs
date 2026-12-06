// Shared harness for Docker integration tests (plan Testing).
//
// These tests require a real Docker daemon and are written to run on
// the target host. They SKIP HONESTLY (t.skip with the reason) when:
//   - MOLECULE_DOCKER_IT is not set to 1, or
//   - no Docker socket / daemon answers, or
//   - a named prerequisite (image, env var) is absent.
// A skip is not a pass: #35 closes only on the live E2E evidence in
// the plan, not on these tests.
import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";

export function run(argv, opts = {}) {
  const res = spawnSync(argv[0], argv.slice(1), {
    encoding: "utf8", timeout: opts.timeoutMs ?? 600_000,
    cwd: opts.cwd, env: opts.env ? { ...process.env, ...opts.env } : process.env,
    maxBuffer: 64 * 1024 * 1024,
  });
  return { status: res.status, stdout: res.stdout ?? "", stderr: res.stderr ?? "", error: res.error ?? null };
}

export function dockerReason() {
  if (process.env.MOLECULE_DOCKER_IT !== "1") {
    return "MOLECULE_DOCKER_IT != 1 (integration tests are opt-in on the target host)";
  }
  const socket = process.env.DOCKER_SOCKET ?? "/var/run/docker.sock";
  if (!existsSync(socket)) return `no Docker socket at ${socket}`;
  const res = run(["docker", "version", "--format", "{{.Server.Version}}"], { timeoutMs: 30_000 });
  if (res.status !== 0) return `Docker daemon does not answer: ${res.stderr.trim()}`;
  return null;
}

/** Returns true when the test should run; otherwise skips with reason. */
export function requireDocker(t) {
  const reason = dockerReason();
  if (reason) { t.skip(reason); return false; }
  return true;
}

export function imageExists(ref) {
  return run(["docker", "image", "inspect", ref]).status === 0;
}

export function inspect(ref) {
  const res = run(["docker", "inspect", ref]);
  if (res.status !== 0) return null;
  try { return JSON.parse(res.stdout)[0] ?? null; } catch { return null; }
}

export const UPDATER_IMAGE = process.env.MOLECULE_IT_UPDATER_IMAGE ?? "molecule-updater:current";
export const APP_IMAGE = process.env.MOLECULE_IT_APP_IMAGE ?? "molecule-web:current";
export const PROJECT_DIR = process.env.MOLECULE_IT_PROJECT_DIR ?? null;
