/**
 * Rotating log file (Step 13, D-20).
 *
 * The engine's stderr is drained to `<userData>/logs/engine.log`
 * (see bridge.ts, D-OBS-1). Unbounded, that file grows forever on a
 * long-running install; D-20 fixes the policy: rotate at 10 MiB,
 * keep 5 files (`engine.log.1` … `engine.log.5`). Rotation never
 * touches the audit chain — audit lives in SQLite, not in this log.
 *
 * This module has no Electron dependency so it can be unit-tested
 * with plain Node (see scripts/log-rotation-test.mjs, run by
 * scripts/step13-verify.mjs). A failure to write or rotate must
 * never break the engine: callers treat a thrown error as "logging
 * is off" and carry on.
 */
import {
  closeSync,
  existsSync,
  fstatSync,
  mkdirSync,
  openSync,
  renameSync,
  rmSync,
  writeSync,
} from "node:fs";
import path from "node:path";

export interface RotatingLogOptions {
  /** Rotate when the current file would exceed this size. Default 10 MiB (D-20). */
  maxBytes?: number;
  /** Number of rotated files to keep (`<name>.1` … `<name>.N`). Default 5 (D-20). */
  keep?: number;
}

export class RotatingLog {
  private readonly dir: string;
  private readonly name: string;
  private readonly maxBytes: number;
  private readonly keep: number;
  private fd: number | null = null;
  private size = 0;
  private failed = false;

  constructor(dir: string, name: string, options: RotatingLogOptions = {}) {
    this.dir = dir;
    this.name = name;
    this.maxBytes = options.maxBytes ?? 10 * 1024 * 1024;
    this.keep = options.keep ?? 5;
  }

  /** Current file size in bytes (0 when no file is open). Test hook. */
  currentSize(): number {
    return this.size;
  }

  /** Whether the log has failed (disk error, permissions, …). Test hook. */
  hasFailed(): boolean {
    return this.failed;
  }

  write(line: string): void {
    if (this.failed) return;
    try {
      this.open();
      const text = line.endsWith("\n") ? line : `${line}\n`;
      const bytes = Buffer.byteLength(text, "utf8");
      if (this.size + bytes > this.maxBytes) this.rotate();
      if (this.fd === null) return;
      writeSync(this.fd, text);
      this.size += bytes;
    } catch {
      this.failed = true;
      this.close();
    }
  }

  close(): void {
    if (this.fd !== null) {
      try {
        closeSync(this.fd);
      } catch {
        // Best-effort close; the log is already failing or done.
      }
      this.fd = null;
    }
  }

  private filePath(n: number): string {
    return path.join(this.dir, n === 0 ? this.name : `${this.name}.${n}`);
  }

  private open(): void {
    if (this.fd !== null) return;
    mkdirSync(this.dir, { recursive: true });
    this.fd = openSync(this.filePath(0), "a");
    this.size = fstatSync(this.fd).size;
  }

  /**
   * Rotate: drop the oldest (`<name>.<keep>`), shift the rest up by
   * one, move the current file to `<name>.1`, and reopen empty.
   * A rotation failure marks the log failed rather than throwing —
   * logging must never break the engine.
   */
  private rotate(): void {
    this.close();
    try {
      const oldest = this.filePath(this.keep);
      if (existsSync(oldest)) rmSync(oldest);
      for (let n = this.keep - 1; n >= 1; n--) {
        const from = this.filePath(n);
        if (existsSync(from)) renameSync(from, this.filePath(n + 1));
      }
      const current = this.filePath(0);
      if (existsSync(current)) renameSync(current, this.filePath(1));
    } catch {
      this.failed = true;
      return;
    }
    this.size = 0;
  }
}
