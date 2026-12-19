// Self-developed update discovery and install coordination for Jeeves General.
const RELEASES_PAGE = "https://github.com/ChrisVip001/Jeeves/releases";
const RELEASES_API = "https://api.github.com/repos/ChrisVip001/Jeeves/releases";

function parseVersion(value) {
  const match = /^v?(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?$/.exec(String(value || ""));
  if (!match) return null;
  return { nums: [Number(match[1]), Number(match[2]), Number(match[3])], pre: match[4] || "" };
}

function compareVersions(a, b) {
  const left = parseVersion(a);
  const right = parseVersion(b);
  if (!left || !right) throw new Error("Invalid version");
  for (let index = 0; index < 3; index++) {
    if (left.nums[index] !== right.nums[index]) return left.nums[index] > right.nums[index] ? 1 : -1;
  }
  if (left.pre === right.pre) return 0;
  if (!left.pre) return 1;
  if (!right.pre) return -1;
  return left.pre > right.pre ? 1 : -1;
}

async function publishedReleases(channel, request = fetch) {
  if (!["preview", "stable"].includes(channel)) throw new Error("Invalid update channel");
  const response = await request(channel === "stable" ? `${RELEASES_API}/latest` : `${RELEASES_API}?per_page=100`, {
    headers: { Accept: "application/vnd.github+json", "User-Agent": "Jeeves-General-desktop" },
    signal: AbortSignal.timeout(20000),
  });
  if (response.status === 404 && channel === "stable") return [];
  if (!response.ok) throw new Error("Release discovery failed");
  const data = await response.json();
  if (channel === "stable") return [data];
  if (!Array.isArray(data)) throw new Error("Invalid release response");
  return data;
}

function latestRelease(releases, current, channel) {
  if (!parseVersion(current) || !["preview", "stable"].includes(channel)) throw new Error("Invalid update settings");
  return (
    releases
      .filter((release) => {
        if (release.draft) return false;
        // Older projects in this repository have higher tags but no General desktop packages.
        if (!release.assets?.some(({ name }) =>
          /^jeeves[._ -].*\.(dmg|zip|appimage|deb|rpm)$/i.test(name))) return false;
        const parsed = parseVersion(release.tag_name);
        if (!parsed || release.tag_name !== `v${parsed.nums.join(".")}${parsed.pre ? `-${parsed.pre}` : ""}`) return false;
        if (channel === "stable" && parsed.pre) return false;
        return compareVersions(release.tag_name, current) > 0;
      })
      .sort((a, b) => compareVersions(b.tag_name, a.tag_name))[0] || null
  );
}

function installerNames(version, platform, arch, packageType) {
  if (platform === "darwin" && arch === "arm64") return [`Jeeves-${version}-arm64.dmg`];
  if (platform === "darwin" && arch === "x64") return [`Jeeves-${version}.dmg`];
  if (platform === "linux" && arch === "x64") {
    if (packageType === "deb") return [`jeeves-desktop_${version}_amd64.deb`];
    if (packageType === "rpm") return [`jeeves-desktop-${version}.x86_64.rpm`];
    return [`Jeeves-${version}.AppImage`];
  }
  return [];
}

function installerURL(release, platform, arch, packageType) {
  const version = String(release.tag_name || "").replace(/^v/, "");
  for (const name of installerNames(version, platform, arch, packageType)) {
    const url = `${RELEASES_PAGE}/download/${release.tag_name}/${encodeURIComponent(name)}`;
    if (release.assets?.some((asset) => asset.name === name && asset.browser_download_url === url)) return url;
  }
  return null;
}

function delay(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

// With autoInstallOnAppQuit=false, downloading the ZIP does not yet ask Squirrel
// to validate/stage it. Wait for the native confirmation before stopping the service.
function prepareMacInstall(nativeUpdater, timeoutMs = 120000) {
  return new Promise((resolve, reject) => {
    const finish = (error) => {
      clearTimeout(timer);
      nativeUpdater.removeListener("update-downloaded", done);
      nativeUpdater.removeListener("error", fail);
      if (error) reject(error);
      else resolve();
    };
    const done = () => finish();
    const fail = (error) => finish(error);
    const timer = setTimeout(
      () => fail(new Error("Native update validation timed out")),
      timeoutMs,
    );
    nativeUpdater.once("update-downloaded", done);
    nativeUpdater.once("error", fail);
    try {
      nativeUpdater.checkForUpdates();
    } catch (error) {
      fail(error);
    }
  });
}

function createUpdates({
  currentVersion,
  channel,
  platform,
  arch,
  packageType,
  macSigned = false,
  getUpdater = () => null,
  showDialog,
  openExternal,
  callService,
  saveDrafts = async () => {},
  releases = publishedReleases,
}) {
  let pending = null;
  let ready = null;
  let autoUpdater = null;
  let failed = false;

  function updater() {
    if (!autoUpdater) {
      autoUpdater = getUpdater();
      if (!autoUpdater) throw new Error("Native updater is available only in packaged builds");
      autoUpdater.logger = null;
      autoUpdater.autoDownload = false;
      autoUpdater.autoInstallOnAppQuit = false;
      autoUpdater.allowPrerelease = channel === "preview";
      autoUpdater.allowDowngrade = false;
      autoUpdater.on("error", () => {
        failed = true;
        ready = null;
      });
    }
    return autoUpdater;
  }

  async function manual(release, reason) {
    const url = installerURL(release, platform, arch, packageType);
    const answer = await showDialog({
      type: "info",
      message: `Jeeves General ${release.tag_name.replace(/^v/, "")} is available`,
      detail: `${reason}\n${url ? "Download the installer for this computer and install it manually." : "No matching installer was found. Open the release page to review supported platforms."}`,
      buttons: [url ? "Open installer download" : "Open release page", "Later"],
      cancelId: 1,
    });
    if (answer.response !== 0) return { message: "Update postponed." };
    await openExternal(url || `${RELEASES_PAGE}/tag/${release.tag_name}`);
    return { message: "Opened the official download. Finish tasks and close Jeeves General before replacing the app." };
  }

  async function install() {
    const release = ready;
    const answer = await showDialog({
      type: "info",
      message: `Jeeves General ${release.tag_name.replace(/^v/, "")} is ready`,
      detail: "Installation waits until running tasks and integrated terminals are finished.",
      buttons: ["Restart and install", "Later"],
      cancelId: 1,
    });
    if (answer.response !== 0) return { message: "Update downloaded. Check for updates again when ready to install." };
    try {
      const health = await callService("/api/ping", {});
      if (health.busy !== false) {
        return { message: "Finish running tasks and close integrated terminals before installing." };
      }
      if (failed || !ready) throw new Error("Update is no longer ready");
      await saveDrafts();
      await callService("/api/shutdown", {});
      updater().quitAndInstall(false, true);
      return { message: "Restarting to install the update." };
    } catch (error) {
      return { message: `Update install was not completed: ${error.message}` };
    }
  }

  async function check() {
    let release;
    try {
      release = latestRelease(await releases(channel), currentVersion, channel);
    } catch (error) {
      return { message: `Could not check for updates: ${error.message}` };
    }
    if (!release) return { message: `Jeeves General ${currentVersion} is up to date on ${channel}.` };
    if (platform === "darwin" && !macSigned) {
      return manual(release, "This development build is not signed for in-place updates.");
    }
    try {
      const nativeUpdater = updater();
      pending = release;
      failed = false;
      if (platform === "darwin") {
        await prepareMacInstall(nativeUpdater);
        ready = release;
      } else {
        await new Promise((resolve, reject) => {
          const onError = (error) => {
            nativeUpdater.removeListener("update-downloaded", onDone);
            reject(error);
          };
          const onDone = () => {
            nativeUpdater.removeListener("error", onError);
            ready = release;
            resolve();
          };
          nativeUpdater.once("error", onError);
          nativeUpdater.once("update-downloaded", onDone);
          nativeUpdater.checkForUpdates();
        });
      }
      return install();
    } catch (error) {
      if (!error || !/postponed|ready/i.test(error.message || "")) {
        return manual(release, `Native update could not be prepared: ${error.message}`);
      }
      return { message: error.message };
    }
  }

  return { check, install };
}

module.exports = {
  createUpdates,
  prepareMacInstall,
  publishedReleases,
  latestRelease,
  installerNames,
  installerURL,
  compareVersions,
};
