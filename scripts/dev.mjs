// Dev runner: starts the Vite renderer, then Electron pointing at it.
// No extra dependencies — plain Node child processes.
import { spawn } from "node:child_process";

const vite = spawn("npx", ["vite", "--port", "5173", "--strictPort"], {
  stdio: "inherit",
  env: { ...process.env },
});

const shutdown = () => {
  vite.kill("SIGTERM");
  process.exit(0);
};
process.on("SIGINT", shutdown);
process.on("SIGTERM", shutdown);

const ready = new Promise((resolve) => {
  const timer = setTimeout(resolve, 2500);
  vite.stdout?.on("data", (d) => {
    if (String(d).includes("Local:")) {
      clearTimeout(timer);
      resolve();
    }
  });
  vite.stderr?.on("data", () => undefined);
});

await ready;

const electron = spawn(
  "npx",
  ["electron", "."],
  {
    stdio: "inherit",
    env: { ...process.env, VITE_DEV_SERVER_URL: "http://localhost:5173" },
  },
);
electron.on("exit", (code) => {
  vite.kill("SIGTERM");
  process.exit(code ?? 0);
});
