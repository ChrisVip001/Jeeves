// Self-developed Electron shell for Jeeves.
// It starts the local Jeeves service in the background and shows it
// in an isolated window; the service outlives the window so turns keep running.
const {
  app,
  BrowserWindow,
  Menu,
  clipboard,
  dialog,
  globalShortcut,
  ipcMain,
  nativeImage,
  nativeTheme,
  screen,
  shell,
} = require("electron");
const { spawn } = require("node:child_process");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const recovery = require("./recovery");
const { createNotices } = require("./notice");

const SMOKE = process.env.JEEVES_DESKTOP_SMOKE === "1";
const DEVELOPMENT = !app.isPackaged || require("./package.json").jeevesDevBuild === true;
let win = null;
let address = null;
let allowedOrigin = null;
let serviceBin = null;
let restarting = null;
let checking = false;
let misses = 0;
let unseenTurns = 0;

function windowBackground() {
  return nativeTheme.shouldUseDarkColors ? "#0f0f11" : "#ffffff";
}

nativeTheme.on("updated", () => {
  if (win && !win.isDestroyed()) win.setBackgroundColor(windowBackground());
});

function readJson(file) {
  try {
    const value = JSON.parse(fs.readFileSync(file, "utf8"));
    return value && typeof value === "object" && !Array.isArray(value) ? value : {};
  } catch {
    return {};
  }
}

function remember(file, changes) {
  try {
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, JSON.stringify({ ...readJson(file), ...changes }) + "\n");
  } catch {
    // preferences are best-effort
  }
}

function windowStateFile() {
  return path.join(app.getPath("userData"), "window-state.json");
}
function desktopStateFile() {
  return path.join(app.getPath("userData"), "state.json");
}
function recoveryPath() {
  return path.join(app.getPath("userData"), "recovery.json");
}

function loadWindowState() {
  const data = readJson(windowStateFile());
  return {
    width: Math.max(760, Math.min(4096, Number(data.width) || 1280)),
    height: Math.max(520, Math.min(2560, Number(data.height) || 820)),
    x: Number.isFinite(data.x) ? data.x : undefined,
    y: Number.isFinite(data.y) ? data.y : undefined,
    maximized: data.maximized === true,
  };
}

function saveWindowState() {
  if (!win || win.isDestroyed()) return;
  try {
    const bounds = win.getNormalBounds();
    fs.mkdirSync(app.getPath("userData"), { recursive: true });
    fs.writeFileSync(
      windowStateFile(),
      JSON.stringify({
        width: bounds.width,
        height: bounds.height,
        x: bounds.x,
        y: bounds.y,
        maximized: win.isMaximized(),
      }) + "\n",
    );
  } catch {
    // never block quit on a preference write
  }
}

const readState = () => readJson(desktopStateFile());
const rememberState = (changes) => remember(desktopStateFile(), changes);
const isFolder = (folder) => {
  try {
    return typeof folder === "string" && fs.statSync(folder).isDirectory();
  } catch {
    return false;
  }
};
const selectedFolder = () => {
  const { folder } = readState();
  return isFolder(folder) ? folder : null;
};
const lastFolder = () => selectedFolder() || os.homedir();
const rememberFolder = (folder) => {
  if (folder === null || isFolder(folder)) rememberState({ folder });
};

function dataFolder() {
  const home = process.env.JEEVES_HOME || path.join(os.homedir(), ".jeeves");
  return path.join(home, "general");
}

function findBinary() {
  const candidates = [process.env.JEEVES_GENERAL_BIN, process.env.JEEVES_BIN];
  if (app.isPackaged) candidates.push(path.join(process.resourcesPath, "bin", "jeevesd"));
  candidates.push(
    path.join(__dirname, "..", "..", "target", "debug", "jeevesd"),
    path.join(__dirname, "..", "..", "target", "release", "jeevesd"),
  );
  const chosen = readState().cli;
  if (chosen) candidates.push(chosen);
  for (const candidate of candidates) {
    if (candidate && fs.existsSync(candidate)) return candidate;
  }
  return null;
}

function startServer(bin) {
  return new Promise((resolve, reject) => {
    let out = "";
    let err = "";
    const run = spawn(bin, ["--background"], {
      cwd: lastFolder(),
      stdio: ["ignore", "pipe", "pipe"],
      env: process.env,
    });
    const timer = setTimeout(() => {
      run.kill();
      reject(new Error("Local service startup timed out (45 seconds)."));
    }, 45000);
    run.on("error", (error) => {
      clearTimeout(timer);
      reject(error);
    });
    run.stdout.on("data", (chunk) => {
      out += chunk;
    });
    run.stderr.on("data", (chunk) => {
      err = (err + chunk).slice(-4000);
    });
    run.on("exit", (code) => {
      clearTimeout(timer);
      try {
        const server = JSON.parse((out.split("\n")[0] || "").trim());
        const url = new URL(server.url);
        if (
          url.protocol !== "http:" ||
          url.hostname !== "127.0.0.1" ||
          !url.searchParams.get("token")
        ) {
          throw new Error("The CLI returned an invalid local service address.");
        }
        resolve({ url: url.href, stale: server.stale === true, reused: server.reused === true });
      } catch (error) {
        reject(
          new Error(
            err.trim() ||
              `jeevesd --background exited with status ${code}${out ? `: ${out.trim().slice(0, 200)}` : ""}`,
          ),
        );
      }
    });
  });
}

async function callService(route, body = undefined) {
  const base = new URL(address);
  const result = await fetch(base.origin + route, {
    method: body === undefined ? "GET" : "POST",
    headers: {
      Authorization: `Bearer ${base.searchParams.get("token")}`,
      "Content-Type": "application/json",
    },
    ...(body === undefined ? {} : { body: JSON.stringify(body) }),
    signal: AbortSignal.timeout(10000),
  });
  const data = await result.json().catch(() => ({}));
  if (!result.ok) throw new Error(data.error || "The local service refused this operation.");
  return data;
}

async function pingService() {
  const base = new URL(address);
  const reply = await fetch(`${base.origin}/api/ping`, {
    headers: { Authorization: `Bearer ${base.searchParams.get("token")}` },
    signal: AbortSignal.timeout(4000),
  });
  if (!reply.ok) return null;
  return reply.json();
}

async function restartService(stop = true, bin = serviceBin) {
  if (restarting) return restarting;
  restarting = (async () => {
    const hash = win ? new URL(win.webContents.getURL()).hash : readState().hash || "";
    if (win) await win.webContents.executeJavaScript("document.body.style.opacity = '0.55'").catch(() => {});
    if (stop && address) {
      await callService("/api/shutdown", {}).catch(() => {});
      await new Promise((resolve) => setTimeout(resolve, 750));
    }
    const server = await startServer(bin);
    address = server.url;
    allowedOrigin = new URL(address).origin;
    if (win) await win.loadURL(address + hash);
  })();
  try {
    await restarting;
  } finally {
    restarting = null;
    if (win) win.webContents.executeJavaScript("document.body.style.opacity = '1'").catch(() => {});
  }
}

function keepServer(bin) {
  setInterval(async () => {
    if (!address || !win || restarting || checking) return;
    checking = true;
    try {
      const reply = await pingService().catch(() => null);
      misses = reply ? 0 : misses + 1;
      if (misses >= 2) {
        misses = 0;
        await restartService(true, bin).catch(() => {});
      }
    } finally {
      checking = false;
    }
  }, 45000);
}

const tell = (name, value) => {
  if (win && !win.isDestroyed()) win.webContents.send("command", name, value);
};

// Summon the local bar without bringing Jeeves in front of the target app.
// The shortcut cannot approve a share or provide a desktop instruction.
let desktopKey = "";
function setDesktopKey(binding) {
  if (process.platform !== "darwin" || SMOKE) return true;
  const next = (binding || "").replace("Mod", "Command");
  if (next === desktopKey) return true;
  if (desktopKey) globalShortcut.unregister(desktopKey);
  desktopKey = "";
  if (!next) return true;
  if (!globalShortcut.register(next, () => tell("desktop-control"))) return false;
  desktopKey = next;
  return true;
}

async function pickFolder() {
  const picked = await dialog.showOpenDialog(win, {
    properties: ["openDirectory", "createDirectory"],
    defaultPath: lastFolder(),
  });
  if (picked.canceled || !picked.filePaths.length) return null;
  rememberFolder(picked.filePaths[0]);
  return picked.filePaths[0];
}

function buildMenu() {
  const mac = process.platform === "darwin";
  const shortcuts = readState().shortcuts || {};
  const accelerator = (name, fallback) => (shortcuts[name] || fallback).replace("Mod", "CmdOrCtrl");
  const settings = {
    label: "Settings…",
    accelerator: accelerator("settings", "Mod+,"),
    click: () => tell("settings"),
  };
  const template = [
    ...(mac
      ? [
          {
            role: "appMenu",
            submenu: [
              { role: "about" },
              { type: "separator" },
              settings,
              { type: "separator" },
              { role: "hide" },
              { role: "hideOthers" },
              { role: "unhide" },
              { type: "separator" },
              { role: "quit" },
            ],
          },
        ]
      : []),
    {
      label: "File",
      submenu: [
        { label: "New Session", accelerator: accelerator("new", "Mod+N"), click: () => tell("new") },
        {
          label: "Open Folder…",
          accelerator: "CmdOrCtrl+O",
          click: async () => {
            const folder = await pickFolder();
            if (folder) tell("folder", folder);
          },
        },
        { type: "separator" },
        { label: "Restart Local Service", click: () => restartService(true).catch(() => {}) },
        { label: "Open Data Folder", click: () => shell.openPath(dataFolder()) },
        ...(mac ? [] : [{ type: "separator" }, settings, { type: "separator" }, { role: "quit" }]),
      ],
    },
    {
      label: "Edit",
      submenu: [
        { role: "undo" },
        { role: "redo" },
        { type: "separator" },
        { role: "cut" },
        { role: "copy" },
        { role: "paste" },
        { role: "selectAll" },
        { type: "separator" },
        { label: "Find…", accelerator: "CmdOrCtrl+F", click: () => tell("findtext") },
      ],
    },
    {
      label: "View",
      submenu: [
        ...["files", "diff", "git", "terminal", "skills", "mcp"].map((key) => ({
          label: key.charAt(0).toUpperCase() + key.slice(1),
          accelerator: shortcuts[key] ? accelerator(key) : undefined,
          click: () => tell("workbench", key),
        })),
        { type: "separator" },
        { role: "reload" },
        { role: "toggleDevTools" },
        { type: "separator" },
        { role: "resetZoom" },
        { role: "zoomIn" },
        { role: "zoomOut" },
        { type: "separator" },
        { role: "togglefullscreen" },
      ],
    },
    { role: "windowMenu" },
    {
      role: "help",
      submenu: [
        {
          label: "Check for Updates…",
          click: async () => {
            const result = await checkUpdates();
            dialog.showMessageBox(win, { type: "info", message: result.message });
          },
        },
        { label: "Service Health", click: () => tell("health") },
      ],
    },
  ];
  Menu.setApplicationMenu(Menu.buildFromTemplate(template));
}

let installedUpdates = null;
async function checkUpdates() {
  if (DEVELOPMENT) {
    return { message: "Updates are available in installed releases, not development builds." };
  }
  if (!installedUpdates) {
    const { createUpdates } = require("./updates");
    let updaterGetter = () => null;
    try {
      updaterGetter = () => require("electron-updater").autoUpdater;
    } catch {
      // the native updater is optional in packaged builds
    }
    installedUpdates = createUpdates({
      currentVersion: app.getVersion(),
      channel: "stable",
      platform: process.platform,
      arch: app.runningUnderARM64Translation ? "arm64" : process.arch,
      packageType: process.env.APPIMAGE ? "AppImage" : "",
      macSigned: false,
      getUpdater: updaterGetter,
      showDialog: (options) => dialog.showMessageBox(win, options),
      openExternal: (url) => shell.openExternal(url),
      callService,
    });
  }
  return installedUpdates.check();
}

function trusted(event) {
  try {
    if (event.sender !== win?.webContents) return false;
    const source = event.senderFrame?.url || win.webContents.getURL();
    return new URL(source).origin === allowedOrigin;
  } catch {
    return false;
  }
}

const notices = createNotices({
  BrowserWindow,
  screen,
  platform: process.platform,
  onOpen(id) {
    if (!win) return;
    if (win.isMinimized()) win.restore();
    win.show();
    win.focus();
    if (id) tell("session", id);
  },
});

ipcMain.on("notify", (event, title, body, id, look) => {
  if (!trusted(event) || !win || win.isFocused()) return;
  const style = look && typeof look === "object" ? look : {};
  notices.show({
    title: String(title || "Jeeves").slice(0, 200),
    body: String(body || "").slice(0, 500),
    id: String(id || ""),
    look: style.ok === false ? "err" : style.warn ? "warn" : "ok",
    dark: Boolean(style.dark),
    lang: String(style.lang || "en").slice(0, 16),
  });
});
ipcMain.on("focus", (event) => {
  if (!trusted(event) || !win) return;
  if (win.isMinimized()) win.restore();
  win.show();
  win.focus();
});
ipcMain.handle("file-thumbnail", async (event, file) => {
  if (!trusted(event)) throw new Error("Untrusted window");
  if (!["darwin", "win32"].includes(process.platform) || typeof file !== "string" || file.includes("\0")
    || !path.isAbsolute(file) || /^(?:\\\\|\/\/)/.test(file)
    || !/\.(pdf|xlsx?|ods|docx?|odt|pptx?|odp|pages|numbers|key)$/i.test(file)) return "";
  try {
    const stat = await fs.promises.stat(file);
    if (!stat.isFile() || stat.size > 64_000_000) return "";
    const image = await nativeImage.createThumbnailFromPath(file, { width: 320, height: 180 });
    return image.isEmpty() ? "" : image.toDataURL();
  } catch { return ""; }
});
ipcMain.on("notice-resize", (event, height) => notices.resized(event.sender, height));
ipcMain.on("notice-open", (event, id) => notices.clicked(event.sender, id));
ipcMain.on("notice-pointer", (event, over) => notices.pointer(event.sender, over));
ipcMain.on("attention", (event) => {
  if (!trusted(event) || !win || win.isFocused()) return;
  unseenTurns += 1;
  if (app.dock && !win.isFocused()) app.dock.setBadge(String(unseenTurns));
});

ipcMain.handle("jeeves:open-data-folder", async () => {
  await shell.openPath(dataFolder());
  return true;
});
ipcMain.handle("jeeves:clipboard-image", () => {
  const image = clipboard.readImage();
  return image.isEmpty() ? null : image.toDataURL();
});
ipcMain.handle("pick-folder", async (event) => {
  if (event && event.sender && !trusted(event)) throw new Error("Untrusted window");
  return pickFolder();
});
ipcMain.handle("last-folder", () => selectedFolder());
ipcMain.on("folder", (event, folder) => {
  if (trusted(event)) rememberFolder(folder);
});
ipcMain.handle("restart-service", async (event) => {
  if (!trusted(event)) throw new Error("Untrusted window");
  await restartService(true);
  return { ok: true };
});
ipcMain.handle("check-updates", async (event) => {
  if (!trusted(event)) throw new Error("Untrusted window");
  return checkUpdates();
});
ipcMain.handle("save-ui-state", (event, changes) => {
  if (!trusted(event)) throw new Error("Untrusted window");
  recovery.save(recoveryPath(), changes);
});
ipcMain.handle("ack-ui-state", (event, changes) => {
  if (!trusted(event)) throw new Error("Untrusted window");
  recovery.ack(recoveryPath(), changes);
});
ipcMain.handle("save-as", async (event, name) => {
  if (!trusted(event)) throw new Error("Untrusted window");
  const result = await dialog.showSaveDialog(win, { defaultPath: path.basename(String(name || "artifact")) });
  return result.canceled ? null : result.filePath;
});
ipcMain.handle("set-shortcuts", (event, keys) => {
  if (!trusted(event) || !keys || typeof keys !== "object") throw new Error("Invalid shortcut request");
  const allowed = new Set(["new", "settings", "sidebar", "files", "diff", "git", "terminal", "skills", "mcp"]);
  if (process.platform === "darwin") allowed.add("desktopControl");
  const values = Object.values(keys);
  if (
    new Set(values).size !== values.length ||
    Object.entries(keys).some(
      ([key, value]) =>
        !allowed.has(key) ||
        typeof value !== "string" ||
        (key === "desktopControl"
          ? !/^Mod\+(?:Alt\+(?:Shift\+)?|Shift\+)(?:[A-Z0-9]|Space)$/.test(value)
          : !/^(?:Mod\+)?(?:Alt\+)?(?:Shift\+)?[A-Z0-9,./;`=-]$/.test(value)),
    )
  ) {
    throw new Error("Invalid or conflicting shortcut");
  }
  rememberState({ shortcuts: keys });
  buildMenu();
  return setDesktopKey(keys.desktopControl);
});

function createWindow(url) {
  allowedOrigin = new URL(url).origin;
  const state = loadWindowState();
  win = new BrowserWindow({
    width: state.width,
    height: state.height,
    x: state.x,
    y: state.y,
    minWidth: 760,
    minHeight: 520,
    show: false,
    title: "Jeeves",
    icon: path.join(__dirname, "build", "icon.png"),
    backgroundColor: windowBackground(),
    ...(process.platform === "darwin" ? { titleBarStyle: "hiddenInset" } : {}),
    webPreferences: {
      preload: path.join(__dirname, "preload.js"),
      contextIsolation: true,
      nodeIntegration: false,
      sandbox: true,
      devTools: true,
    },
  });
  if (state.maximized) win.maximize();
  win.on("resize", saveWindowState);
  win.on("move", saveWindowState);
  win.on("close", saveWindowState);
  win.on("focus", () => {
    notices.clear();
    unseenTurns = 0;
    if (app.dock) app.dock.setBadge("");
    if (win) win.flashFrame(false);
  });
  win.on("closed", () => {
    setDesktopKey("");
    win = null;
    notices.close();
  });
  if (SMOKE) {
    win.webContents.once("did-finish-load", async () => {
      try {
        const report = await win.webContents.executeJavaScript(
          "(() => ({ title: document.title, page: Boolean(document.getElementById('log') && document.getElementById('composer')), " +
            "actions: typeof rewind === 'function' && typeof branch === 'function' && typeof showContext === 'function', " +
            "bridge: typeof window.jeevesDesktop?.pickFolder, ready: typeof window.jeevesDesktop === 'object', " +
            "desktopControl: document.getElementById('desktop-control')?.hidden === (window.jeevesDesktop?.platform !== 'darwin'), " +
            "signedIn: !location.search.includes('token=') }))()",
        );
        const shortcuts = readState().shortcuts;
        report.shortcuts = ["new", "settings", "files", "git", "terminal"].every(key => shortcuts?.[key]) &&
          (process.platform !== "darwin" || shortcuts.desktopControl === "Mod+Shift+Space");
        const capabilities = await callService("/api/follow-ups");
        report.follow = capabilities.enabled && capabilities.device_enabled && capabilities.items.length === 0;
        const ready = report.follow && report.shortcuts && report.page && report.actions && report.ready &&
          report.signedIn && report.desktopControl;
        await callService("/api/shutdown", {});
        console.log(JSON.stringify(report));
        app.exit(ready && report.bridge === "function" ? 0 : 1);
      } catch (error) {
        console.log(JSON.stringify({ error: error.message }));
        app.exit(1);
      }
    });
  }
  let shown = false;
  const reveal = () => {
    if (shown || !win || win.isDestroyed()) return;
    shown = true;
    win.show();
  };
  win.once("ready-to-show", reveal);
  win.webContents.once("did-finish-load", reveal);
  win.webContents.once("did-fail-load", reveal);
  win.webContents.setWindowOpenHandler(({ url: target }) => {
    if (/^https?:\/\//.test(target)) shell.openExternal(target);
    return { action: "deny" };
  });
  win.webContents.on("will-navigate", (event, target) => {
    let targetOrigin = "";
    try {
      targetOrigin = new URL(target).origin;
    } catch {
      targetOrigin = "";
    }
    if (targetOrigin !== allowedOrigin) {
      event.preventDefault();
      if (/^https?:\/\//.test(target)) shell.openExternal(target);
    }
  });
  win.loadURL(url);
}

async function launchWithRecovery() {
  let error = "";
  while (true) {
    serviceBin = findBinary();
    if (serviceBin) {
      try {
        const server = await startServer(serviceBin);
        address = server.url;
        allowedOrigin = new URL(address).origin;
        createWindow(address + (readState().hash || ""));
        keepServer(serviceBin);
        if (!DEVELOPMENT && !SMOKE) {
          setTimeout(() => {
            checkUpdates()
              .then((result) => {
                if (result && /available|ready/i.test(result.message || "")) {
                  dialog.showMessageBox(win, { type: "info", message: result.message });
                }
              })
              .catch(() => {});
          }, 15000);
        }
        return;
      } catch (failure) {
        error = failure.message;
      }
    } else {
      error = "jeevesd binary not found. Build it with `cargo build -p jeeves --bin jeevesd`, or set JEEVES_GENERAL_BIN.";
    }
    const answer = await dialog.showMessageBox({
      type: "error",
      title: "Jeeves recovery",
      message: "The local service could not start",
      detail: `${error}\n\nConversations and credentials were not removed.`,
      buttons: ["Retry", "Choose CLI…", "Open data folder", "Quit"],
      defaultId: 0,
      cancelId: 3,
    });
    if (answer.response === 3) {
      app.quit();
      return;
    }
    if (answer.response === 1) {
      const chosen = await dialog.showOpenDialog({
        title: "Choose the jeevesd executable",
        properties: ["openFile"],
      });
      if (!chosen.canceled && chosen.filePaths[0]) rememberState({ cli: chosen.filePaths[0] });
    }
    if (answer.response === 2) await shell.openPath(dataFolder());
  }
}

// Keep existing window state, web storage and the single-instance lock
// across the product rename. Honor a custom user-data directory.
const legacyProfile = path.join(app.getPath("appData"), "Jeeves General");
if (SMOKE) {
  const profile = fs.mkdtempSync(path.join(os.tmpdir(), "jeeves-general-smoke-"));
  app.setPath("userData", profile);
  app.setPath("sessionData", profile);
  process.env.JEEVES_HOME = path.join(profile, "owner");
} else if (app.getPath("userData") === path.join(app.getPath("appData"), "Jeeves") &&
    fs.existsSync(legacyProfile)) {
  app.setPath("userData", legacyProfile);
  app.setPath("sessionData", legacyProfile);
}

const gotLock = app.requestSingleInstanceLock();
if (!gotLock) {
  app.quit();
} else {
  app.on("second-instance", () => {
    if (!win) return;
    if (win.isMinimized()) win.restore();
    win.show();
    win.focus();
  });
  app.on("before-quit", () => {
    app.isQuitting = true;
    setDesktopKey("");
  });
  app.on("activate", async () => {
    if (BrowserWindow.getAllWindows().length === 0) {
      try {
        const server = await startServer(serviceBin || findBinary());
        address = server.url;
        allowedOrigin = new URL(address).origin;
        createWindow(address + (readState().hash || ""));
      } catch (error) {
        dialog.showErrorBox("Jeeves could not start", error.message);
      }
    }
  });
  app.on("window-all-closed", () => {
    notices.close();
    if (process.platform !== "darwin") app.quit();
  });
  app.whenReady().then(async () => {
    buildMenu();
    await launchWithRecovery();
  });
}
