import path from "node:path";
import { app, BrowserWindow, ipcMain } from "electron";
import type { MoleculeMethod } from "../shared/ipc";
import {
  DESIGN_PREVIEW,
  handleMethod,
  onEngineStatusChange,
  startEngine,
  stopEngine,
} from "./bridge";

let mainWindow: BrowserWindow | null = null;

function createWindow(): void {
  mainWindow = new BrowserWindow({
    width: 1440,
    height: 900,
    minWidth: 1024,
    minHeight: 640,
    title: "Molecule — Secure Network Orchestration",
    backgroundColor: "#111C2D",
    webPreferences: {
      preload: path.join(__dirname, "../preload/preload.js"),
      contextIsolation: true,
      nodeIntegration: false,
      sandbox: true,
    },
  });

  const devUrl = process.env.VITE_DEV_SERVER_URL;
  if (devUrl) {
    void mainWindow.loadURL(devUrl);
  } else {
    void mainWindow.loadFile(path.join(__dirname, "../renderer/index.html"));
  }

  mainWindow.on("closed", () => {
    mainWindow = null;
  });
}

ipcMain.handle(
  "molecule:invoke",
  async (_event, method: MoleculeMethod, params?: Record<string, unknown>) =>
    handleMethod(method, params),
);

// Push engine lifecycle changes to the renderer so it can show an
// honest "engine down" state with a restart offer.
onEngineStatusChange((event) => {
  if (mainWindow && !mainWindow.isDestroyed()) {
    mainWindow.webContents.send("molecule:engine-status", event);
  }
});

void app.whenReady().then(async () => {
  if (!DESIGN_PREVIEW) {
    // Start the sidecar engine before the window opens so the first
    // status check already knows whether the backend is available.
    // A failed start is reported honestly, never faked.
    await startEngine();
  }
  createWindow();
  app.on("activate", () => {
    if (BrowserWindow.getAllWindows().length === 0) createWindow();
  });
});

let quitting = false;
app.on("before-quit", (event) => {
  // Give the sidecar engine a clean shutdown (stdin EOF / SIGTERM)
  // before the app exits.
  if (quitting || DESIGN_PREVIEW) return;
  event.preventDefault();
  void stopEngine().then(() => {
    quitting = true;
    app.quit();
  });
});

app.on("window-all-closed", () => {
  if (process.platform !== "darwin") app.quit();
});
