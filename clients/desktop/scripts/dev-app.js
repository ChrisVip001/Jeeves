// Launch the desktop shell from a source checkout with the local Jeeves service binary.
const { spawn } = require("node:child_process");
const path = require("node:path");

const root = path.resolve(__dirname, "..");
let electron;
try {
  electron = require("electron");
} catch {
  console.error("Install desktop devDependencies first: npm install (inside clients/desktop).");
  process.exit(1);
}
const binary = process.env.JEEVES_GENERAL_BIN || path.resolve(root, "..", "..", "target", "release", "jeevesd");
const child = spawn(String(electron), [root, ...process.argv.slice(2)], {
  stdio: "inherit",
  env: { ...process.env, JEEVES_GENERAL_BIN: binary },
});
child.on("exit", (code, signal) => {
  if (signal) process.kill(process.pid, signal);
  process.exit(code ?? 0);
});
