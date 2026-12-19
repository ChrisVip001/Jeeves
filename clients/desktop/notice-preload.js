const { contextBridge, ipcRenderer } = require("electron");
contextBridge.exposeInMainWorld("jeevesNotice", {
  onNotice: (listener) => ipcRenderer.on("notice", (_event, note) => listener(note)),
  onClear: (listener) => ipcRenderer.on("clear", () => listener()),
  resize: (height) => ipcRenderer.send("notice-resize", Math.max(0, Math.round(Number(height) || 0))),
  clicked: (id) => ipcRenderer.send("notice-open", String(id || "")),
  pointer: (over) => ipcRenderer.send("notice-pointer", Boolean(over)),
});
