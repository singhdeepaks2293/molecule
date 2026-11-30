/**
 * Copy the built Rust engine binary into the Electron production build
 * (dist/engine/molecule-engine) so the packaged app can spawn it as a
 * sidecar. Owned by the Electron agent (Phase C contract).
 *
 * The engine itself is built by the engine agent:
 *   cargo build --release   (in rust/)
 *
 * If the binary does not exist yet, this script warns and exits 0 — the
 * Electron build still succeeds, and the app reports the engine as
 * "not installed" honestly at runtime instead of failing the build.
 */
import { copyFileSync, existsSync, mkdirSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const source = path.join(root, "rust", "target", "release", "molecule-engine");
const destDir = path.join(root, "dist", "engine");
const dest = path.join(destDir, "molecule-engine");

if (!existsSync(source)) {
  console.warn(
    `[copy-engine] Rust engine binary not found at ${source}. ` +
      "Skipping copy — the app will report the engine as not installed. " +
      "Build it with `cargo build --release` in rust/ and rebuild.",
  );
  process.exit(0);
}

mkdirSync(destDir, { recursive: true });
copyFileSync(source, dest);
console.log(`[copy-engine] Copied ${source} -> ${dest}`);
