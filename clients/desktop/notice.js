// Self-developed notification cards window for Jeeves General: top-right,
// transparent, no focus, click opens the originating session.
const path = require("node:path");

const WIDTH = 384;
const HEIGHT = 320;
const GAP = 6;

function createNotices({ BrowserWindow, screen, platform = process.platform, onOpen = () => {} }) {
  let win = null;
  let ready = null;

  function place() {
    if (!win || win.isDestroyed()) return;
    const point = screen.getCursorScreenPoint();
    const area = screen.getDisplayNearestPoint(point).workArea;
    win.setBounds({
      x: Math.round(area.x + area.width - WIDTH - GAP),
      y: Math.round(area.y + GAP),
      width: WIDTH,
      height: HEIGHT,
    });
  }

  function open() {
    if (win && !win.isDestroyed()) return ready;
    win = new BrowserWindow({
      width: WIDTH,
      height: HEIGHT,
      show: false,
      frame: false,
      transparent: true,
      backgroundColor: "#00000000",
      hasShadow: false,
      resizable: false,
      movable: false,
      minimizable: false,
      maximizable: false,
      fullscreenable: false,
      skipTaskbar: true,
      focusable: false,
      alwaysOnTop: true,
      acceptFirstMouse: true,
      title: "Jeeves Notice",
      ...(platform === "darwin" ? { type: "panel" } : {}),
      webPreferences: {
        preload: path.join(__dirname, "notice-preload.js"),
        contextIsolation: true,
        nodeIntegration: false,
        sandbox: true,
        autoplayPolicy: "no-user-gesture-required",
        backgroundThrottling: false,
      },
    });
    if (win.setAlwaysOnTop) win.setAlwaysOnTop(true, "floating");
    if (win.setVisibleOnAllWorkspaces) {
      win.setVisibleOnAllWorkspaces(true, { visibleOnFullScreen: true, skipTransformProcessType: true });
    }
    if (win.setIgnoreMouseEvents) win.setIgnoreMouseEvents(true, { forward: true });
    win.on("closed", () => {
      win = null;
      ready = null;
    });
    ready = new Promise((resolve) => win.webContents.once("did-finish-load", resolve));
    win.loadFile(path.join(__dirname, "notice.html"));
    return ready;
  }

  return {
    async show(note) {
      await open();
      if (!win || win.isDestroyed()) return;
      win.webContents.send("notice", note);
    },
    resized(sender, value) {
      if (!win || win.isDestroyed() || sender !== win.webContents) return;
      if (!Number(value)) {
        if (win.setIgnoreMouseEvents) win.setIgnoreMouseEvents(true, { forward: true });
        win.hide();
        return;
      }
      if (win.isVisible()) return;
      place();
      win.showInactive();
    },
    pointer(sender, over) {
      if (!win || win.isDestroyed() || sender !== win.webContents || !win.setIgnoreMouseEvents) return;
      win.setIgnoreMouseEvents(!over, { forward: true });
    },
    clicked(sender, id) {
      if (!win || win.isDestroyed() || sender !== win.webContents) return;
      onOpen(String(id || ""));
    },
    clear() {
      if (win && !win.isDestroyed()) win.webContents.send("clear");
    },
    close() {
      if (win && !win.isDestroyed()) win.destroy();
    },
    get window() {
      return win;
    },
  };
}

module.exports = { createNotices, WIDTH, HEIGHT };
