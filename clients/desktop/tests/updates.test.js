const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const recovery = require("../recovery");
const updates = require("../updates");

(async () => {
  // Recovery: allowed keys, merge, ack, reject invalid keys and oversize.
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "jeeves-desktop-test-"));
  const file = path.join(dir, "ui-state.json");
  recovery.save(file, { "jeeves.draft": { a: 1 }, folded: ["x"] });
  recovery.save(file, { "jeeves.draft": { b: 2 } });
  assert.deepEqual(recovery.read(file)["jeeves.draft"], { a: 1, b: 2 });
  assert.throws(() => recovery.save(file, { "other.key": 1 }), /Invalid UI preference key/);
  recovery.ack(file, { "jeeves.draft": { a: 1 } });
  assert.deepEqual(recovery.read(file)["jeeves.draft"], { b: 2 });

  // Version and release selection.
  assert.equal(updates.compareVersions("v1.2.0", "1.1.9"), 1);
  assert.equal(updates.compareVersions("1.2.0", "1.2.0"), 0);
  const assets = [{ name: "Jeeves.General-arm64.dmg" }];
  const releases = [
    { tag_name: "v1.3.0", draft: true, assets },
    { tag_name: "v1.2.1-beta.1", prerelease: true, assets },
    { tag_name: "v1.2.0", draft: false, prerelease: false, assets },
  ];
  const legacy = { tag_name: "v0.17.0", assets: [{ name: "joy-v0.17.0-aarch64-apple-darwin.tar.gz" }] };
  assert.equal(updates.latestRelease([legacy], "0.2.0", "stable"), null);
  assert.equal(updates.latestRelease([legacy, { tag_name: "v0.2.1", assets }], "0.2.0", "preview").tag_name, "v0.2.1");
  assert.equal(updates.latestRelease(releases, "1.1.0", "stable").tag_name, "v1.2.0");
  assert.equal(updates.latestRelease(releases, "1.1.0", "preview").tag_name, "v1.2.1-beta.1");
  const asset = {
    tag_name: "v1.2.0",
    assets: [{ name: "Jeeves-1.2.0-arm64.dmg", browser_download_url: "https://github.com/ChrisVip001/Jeeves/releases/download/v1.2.0/Jeeves-1.2.0-arm64.dmg" }],
  };
  assert.equal(updates.installerURL(asset, "darwin", "arm64", "dmg"), asset.assets[0].browser_download_url);

  // Update check: signed build downloads and installs after health check, saving drafts and stopping service.
  let healthBusy = false;
  let savedDrafts = 0;
  let stopped = 0;
  let installed = 0;
  const fakeUpdater = () => ({
    on() {}, once(name, fn) { if (name === "update-downloaded") setImmediate(fn); },
    removeListener() {},
    checkForUpdates() {},
    quitAndInstall() { installed += 1; },
  });
  const manager = updates.createUpdates({
    currentVersion: "1.2.0",
    channel: "stable",
    platform: "linux",
    arch: "x64",
    packageType: "AppImage",
    macSigned: true,
    getUpdater: fakeUpdater,
    releases: async () => [{ tag_name: "v1.3.0", draft: false, prerelease: false, assets }],
    showDialog: async () => ({ response: 0 }),
    openExternal: async () => {},
    callService: async (route) => {
      if (route === "/api/ping") return { busy: healthBusy };
      if (route === "/api/shutdown") stopped += 1;
      return {};
    },
    saveDrafts: async () => { savedDrafts += 1; },
  });
  const result = await manager.check();
  assert.match(result.message, /Restarting to install/);
  assert.equal(savedDrafts, 1);
  assert.equal(stopped, 1);
  assert.equal(installed, 1);
  healthBusy = true;
  const busyManager = updates.createUpdates({
    currentVersion: "1.2.0", channel: "stable", platform: "linux", arch: "x64", packageType: "AppImage",
    macSigned: true, getUpdater: fakeUpdater, releases: async () => [{ tag_name: "v1.3.0", draft: false, prerelease: false, assets }],
    showDialog: async () => ({ response: 0 }), openExternal: async () => {},
    callService: async () => ({ busy: true }), saveDrafts: async () => {},
  });
  assert.match((await busyManager.check()).message, /Finish running tasks/);
  const { EventEmitter } = require("node:events");
  const native = new EventEmitter();
  native.checkForUpdates = () => setImmediate(() => native.emit("update-downloaded"));
  await updates.prepareMacInstall(native, 200);
  const broken = new EventEmitter();
  broken.checkForUpdates = () => broken.emit("error", new Error("stage failed"));
  await assert.rejects(() => updates.prepareMacInstall(broken, 200), /stage failed/);
  fs.rmSync(dir, { recursive: true, force: true });
  console.log("desktop recovery/update tests passed");
})().catch((error) => { console.error(error); process.exit(1); });
