// Keep everyday macOS launches on the same signed Dock application.
const { spawn, spawnSync } = require("node:child_process");
const path = require("node:path");

const root = path.resolve(__dirname, "..");
const args = process.argv.slice(2);
if (args[0] === "--source") args.shift();
else if (process.platform === "darwin") {
  require("./mac-dev-app").main();
  return;
}
const build = spawnSync("npm", ["run", "bundle:cli"], { cwd: root, stdio: "inherit" });
if (build.status !== 0) process.exit(build.status ?? 1);
let electron;
try {
  electron = require("electron");
} catch {
  console.error("Install desktop devDependencies first: npm install (inside clients/desktop).");
  process.exit(1);
}
const binary = process.env.JEEVES_GENERAL_BIN || path.resolve(root, "..", "..", "target", "release", "jeevesd");
const child = spawn(String(electron), [root, ...args], {
  stdio: "inherit",
  env: { ...process.env, JEEVES_GENERAL_BIN: binary },
});
child.on("exit", (code, signal) => {
  if (signal) process.kill(process.pid, signal);
  process.exit(code ?? 0);
});
