// Rebuild the local macOS app at the same path the Dock already uses.
const { spawnSync } = require("node:child_process");
const fs = require("node:fs");
const http = require("node:http");
const os = require("node:os");
const path = require("node:path");
const { setTimeout: sleep } = require("node:timers/promises");
const { build } = require("../package.json");
const { selectIdentity, signDevelopmentApp, verifyIdentity } = require("./mac-dev-sign");

const desktop = path.resolve(__dirname, "..");
const repo = path.resolve(desktop, "../..");
const output = path.join(repo, "output");
const binding = path.join(output, "desktop-dev-app.json");
const owner = process.env.JEEVES_HOME || path.join(os.homedir(), ".jeeves");
const registration = path.join(owner, "general", "web-server.json");

function run(command, args, options = {}) {
  const result = spawnSync(command, args, { cwd: desktop, stdio: "inherit", ...options });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(`${path.basename(command)} failed (${result.status ?? result.signal}).`);
  return result.stdout;
}

function readOptional(file) {
  try {
    return fs.readFileSync(file, "utf8").trim();
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
    return "";
  }
}

function appPath(directory, saved) {
  const legacy = readOptional(path.join(directory, "desktop-dev-app.path"));
  const target = path.resolve(directory, legacy || saved?.path || "desktop-dev/Jeeves.app");
  const root = fs.realpathSync(directory);
  if (!target.startsWith(directory + path.sep) || path.basename(target) !== "Jeeves.app") {
    throw new Error("Choose a Jeeves.app path inside the checkout's output directory.");
  }
  const parent = path.dirname(target);
  fs.mkdirSync(parent, { recursive: true });
  const actualParent = fs.realpathSync(parent);
  if (actualParent !== root && !actualParent.startsWith(root + path.sep)) {
    throw new Error("The development app's parent resolves outside the checkout's output directory.");
  }
  const app = path.join(actualParent, "Jeeves.app");
  if (saved && path.relative(root, app) !== saved.path) {
    throw new Error("The configured path differs from the pinned Jeeves.app. Keep the original Dock target.");
  }
  const current = fs.lstatSync(app, { throwIfNoEntry: false });
  if (current) {
    const info = path.join(app, "Contents/Info.plist");
    if (!current.isDirectory() || run("/usr/bin/plutil", ["-extract", "CFBundleIdentifier", "raw", info],
      { stdio: "pipe", encoding: "utf8" }).trim() !== build.appId) {
      throw new Error("The existing target is not the Jeeves application.");
    }
  }
  return app;
}

function localRequest(info, route, method = "GET") {
  const url = new URL(info.url);
  const token = url.searchParams.get("token");
  if (url.protocol !== "http:" || url.hostname !== "127.0.0.1" || +url.port !== info.port || !token) {
    throw new Error("The local service registration has an invalid address.");
  }
  return new Promise((resolve, reject) => {
    const post = method === "POST";
    const headers = { Authorization: `Bearer ${token}` };
    if (post) Object.assign(headers, { "Content-Type": "application/json", "Content-Length": 2 });
    const req = http.request({ host: "127.0.0.1", port: info.port, path: route, method, headers,
      signal: AbortSignal.timeout(3500) }, (res) => {
      let text = "";
      res.setEncoding("utf8");
      res.on("data", (chunk) => { text += chunk; });
      res.on("error", reject);
      res.on("end", () => {
        if (res.statusCode === 409) return reject(new Error("Jeeves started working again. Let it finish before rebuilding."));
        if (res.statusCode !== 200) return reject(new Error(`Local service returned HTTP ${res.statusCode}.`));
        try {
          resolve(JSON.parse(text));
        } catch (error) {
          reject(error);
        }
      });
    });
    req.on("error", reject);
    req.end(post ? "{}" : undefined);
  });
}

async function runningService() {
  const saved = readOptional(registration);
  if (!saved) return null;
  const info = JSON.parse(saved);
  try {
    const ping = await localRequest(info, "/api/ping");
    if (!Number.isSafeInteger(ping.pid) || ping.pid <= 0 || ping.pid !== info.pid) {
      throw new Error("The running service does not match the Jeeves registration.");
    }
    return { info, ping };
  } catch (error) {
    if (error.code === "ECONNREFUSED") return null;
    throw error;
  }
}

async function idleService() {
  const running = await runningService();
  if (!running) return null;
  if (running.ping.busy) throw new Error("Jeeves is running a conversation. Let it finish before rebuilding.");
  const { items } = await localRequest(running.info, "/api/workbench/terminals?after=9007199254740991");
  if (!Array.isArray(items) || items.some((item) => !item.exited)) {
    throw new Error("Close the running Jeeves terminals before rebuilding.");
  }
  return running.info;
}

async function waitFor(check, failure) {
  const deadline = Date.now() + 45000;
  while (Date.now() < deadline) {
    if (await check()) return;
    await sleep(250);
  }
  throw new Error(failure);
}

async function refresh() {
  const saved = fs.existsSync(binding) ? JSON.parse(fs.readFileSync(binding, "utf8")) : undefined;
  if (saved !== undefined && (!saved?.path || !saved.identity)) throw new Error("Invalid desktop-dev-app.json.");
  const target = appPath(output, saved);
  const identities = run("/usr/bin/security", ["find-identity", "-v", "-p", "codesigning"], { stdio: "pipe", encoding: "utf8" });
  const identity = selectIdentity(identities, saved?.identity, process.env.JEEVES_MAC_IDENTITY);
  const installed = saved && fs.existsSync(target) ? target : undefined;
  if (installed) verifyIdentity(installed, identity);
  console.log(`Development identity ${identity.slice(0, 8)}… → ${target}`);
  const arch = process.arch === "arm64" ? "arm64" : "x64";
  const electronDist = path.join(path.dirname(require.resolve("electron/package.json")), "dist");
  if (!fs.existsSync(path.join(electronDist, "Electron.app"))) throw new Error("Run npm ci in clients/desktop first.");
  await idleService();
  const stage = fs.mkdtempSync(path.join(path.dirname(target), ".jeeves-build-"));
  try {
    run("npm", ["run", "bundle:cli"], { env: { ...process.env, JEEVES_DEV_SCREEN_CHECK: "1" } });
    run(path.join(desktop, "node_modules/.bin/electron-builder"), [
      "--mac", `--${arch}`, "--dir", "--publish", "never", "-c.mac.identity=null",
      `-c.electronDist=${electronDist}`, `-c.directories.output=${stage}`, "-c.extraMetadata.jeevesDevBuild=true",
    ], { env: { ...process.env, CSC_IDENTITY_AUTO_DISCOVERY: "false" } });
    const bundle = path.join(stage, arch === "arm64" ? "mac-arm64" : "mac", "Jeeves.app");
    await signDevelopmentApp(bundle, identity, installed);
    const pin = path.join(stage, "desktop-dev-app.json");
    if (!saved) {
      const relative = path.relative(fs.realpathSync(output), target);
      fs.writeFileSync(pin, JSON.stringify({ path: relative, identity }) + "\n");
    }

    await idleService();
    const helper = path.join(__dirname, "mac-dev-lifecycle.swift");
    run("/usr/bin/swift", [helper, "quit", build.appId, repo, fs.realpathSync(output)]);
    const previous = await idleService();
    if (previous) {
      try {
        const stopped = await localRequest(previous, "/api/shutdown", "POST");
        if (!stopped.ok) throw new Error("Jeeves did not accept the shutdown request.");
      } catch (error) {
        // Shutdown may close the response socket. Never retry the POST or
        // replace the bundle on the strength of a connection error alone.
        if (error.code !== "ECONNRESET") throw error;
      }
      await waitFor(async () => {
        try { process.kill(previous.pid, 0); return false; } // existence check only
        catch (error) { if (error.code !== "ESRCH") throw error; }
        return !await runningService();
      }, "The previous Jeeves service did not exit.");
    }
    if (fs.existsSync(target)) {
      run("/usr/bin/swift", [helper, "swap", bundle, target]);
    } else {
      fs.renameSync(bundle, target);
    }
    if (!saved) fs.renameSync(pin, binding);
    if (process.argv.includes("--install-only")) {
      console.log(`Installed ${target}`);
      return;
    }
    // LaunchServices does not inherit variables from the shell.
    const env = process.env.JEEVES_HOME ? ["--env", `JEEVES_HOME=${process.env.JEEVES_HOME}`] : [];
    run("/usr/bin/open", [...env, target]);
    const daemonPath = path.join(target, "Contents/Resources/bin/jeevesd");
    await waitFor(async () => {
      const service = await runningService();
      if (!service || service.ping.pid === previous?.pid) return false;
      const ps = spawnSync("/bin/ps", ["-p", String(service.ping.pid), "-o", "comm="], { encoding: "utf8" });
      return ps.status === 0 && ps.stdout.trim() === daemonPath;
    }, "The development app did not start its bundled Jeeves service.");
    console.log(`Opened ${target}`);
  } finally {
    fs.rmSync(stage, { recursive: true, force: true });
  }
}

function main() {
  if (process.platform !== "darwin" || !["arm64", "x64"].includes(process.arch)) {
    console.error("app:mac requires macOS. Use npm run app:source to launch Electron from source.");
    process.exitCode = 1;
  } else if (process.argv[2] === "--locked") {
    refresh().catch((error) => {
      console.error(error.message);
      process.exitCode = 1;
    });
  } else {
    fs.mkdirSync(output, { recursive: true });
    const result = spawnSync("/usr/bin/lockf", [
      "-k", "-t", "0", path.join(output, ".jeeves-desktop-dev.lock"), process.execPath, __filename, "--locked", ...process.argv.slice(2),
    ], { stdio: "inherit" });
    if (result.status === 75) console.error("Another Jeeves desktop build is in progress.");
    if (result.error) console.error(result.error.message);
    process.exitCode = result.status ?? 1;
  }
}

if (require.main === module) main();
module.exports = { main, appPath };
