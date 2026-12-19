// Isolated preload bridge; the page talks only to its local General HTTP server.
const { contextBridge, ipcRenderer, webFrame, webUtils } = require("electron");

// The macOS window buttons stay the same physical size as the page zoom changes.
if (process.platform === "darwin") {
  const syncZoom = () => document.documentElement.style.setProperty("--window-zoom", String(webFrame.getZoomFactor()));
  window.addEventListener("DOMContentLoaded", syncZoom, { once: true });
  window.addEventListener("resize", syncZoom);
}

contextBridge.exposeInMainWorld("jeevesDesktop", {
  platform: process.platform,
  versions: {
    electron: process.versions.electron,
    chrome: process.versions.chrome,
  },
  openDataFolder: () => ipcRenderer.invoke("jeeves:open-data-folder"),
  focus: () => ipcRenderer.send("focus"),
  pathFor: (file) => {
    try { return webUtils.getPathForFile(file) || ""; } catch { return ""; }
  },
  thumbnailFor: async (file) => {
    try {
      const filePath = webUtils.getPathForFile(file);
      return filePath ? await ipcRenderer.invoke("file-thumbnail", filePath) : "";
    } catch { return ""; }
  },
  readClipboardImage: () => ipcRenderer.invoke("jeeves:clipboard-image"),
  pickFolder: () => ipcRenderer.invoke("pick-folder"),
  lastFolder: () => ipcRenderer.invoke("last-folder"),
  rememberFolder: (folder) => ipcRenderer.send("folder", folder === null ? null : String(folder)),
  notify: (title, body, id, look) =>
    ipcRenderer.send("notify", String(title || ""), String(body || ""), String(id || ""), {
      ok: look?.ok !== false,
      warn: Boolean(look?.warn),
      dark: Boolean(look?.dark),
      lang: String(look?.lang || "en"),
    }),
  attention: () => ipcRenderer.send("attention"),
  restartService: () => ipcRenderer.invoke("restart-service"),
  checkUpdates: () => ipcRenderer.invoke("check-updates"),
  saveAs: (name) => ipcRenderer.invoke("save-as", String(name || "artifact")),
  saveUIState: (changes) => ipcRenderer.invoke("save-ui-state", changes),
  ackUIState: (changes) => ipcRenderer.invoke("ack-ui-state", changes),
  setShortcuts: (keys) => ipcRenderer.invoke("set-shortcuts", keys),
  onCommand: (listener) => ipcRenderer.on("command", (_event, name, value) => listener(name, value)),
});
