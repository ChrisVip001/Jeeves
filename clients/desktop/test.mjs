import assert from "node:assert/strict";
import fs from "node:fs";
import { execFileSync } from "node:child_process";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.dirname(fileURLToPath(import.meta.url));
const pkg = JSON.parse(fs.readFileSync(path.join(root, "package.json"), "utf8"));
assert.equal(pkg.name, "jeeves-general-desktop");
assert.equal(pkg.productName, "Jeeves");
assert.equal(pkg.build.productName, pkg.productName);
assert.equal(pkg.build.appId, "com.jeeves.general");
const lock = JSON.parse(fs.readFileSync(path.join(root, "package-lock.json"), "utf8"));
const cli = fs.readFileSync(path.join(root, "../cli/Cargo.toml"), "utf8");
assert.equal(lock.version, pkg.version);
assert.equal(lock.packages[""].version, pkg.version);
assert.equal(cli.match(/^version\s*=\s*"([^"]+)"/m)?.[1], pkg.version, "CLI and desktop versions must agree");
assert.equal(pkg.main, "main.js");
assert.ok(fs.existsSync(path.join(root, "preload.js")));
const main = fs.readFileSync(path.join(root, "main.js"), "utf8");
const preload = fs.readFileSync(path.join(root, "preload.js"), "utf8");
assert.match(main, /jeevesd/);
assert.match(main, /contextIsolation:\s*true/);
assert.match(main, /nodeIntegration:\s*false/);
assert.match(main, /requestSingleInstanceLock/);
assert.match(main, /setApplicationMenu/);
assert.match(main, /window-state\.json/);
assert.match(main, /setWindowOpenHandler/);
assert.match(main, /clipboard\.readImage/);
assert.match(preload, /readClipboardImage/);
for (const file of ["scripts/bundle-cli.sh", "scripts/dev-app.js", "scripts/release-updates.js", "scripts/render-icons.py", "build/entitlements.mac.plist", "build/icon.png", "build/icon-mac.png"]) {
  assert.ok(fs.existsSync(path.join(root, file)), `${file} missing`);
}
assert.match(pkg.scripts.smoke, /JEEVES_DESKTOP_SMOKE=1/);
assert.equal(pkg.build.mac.entitlements, "build/entitlements.mac.plist");
assert.ok(pkg.build.mac.extraResources.some(({ from, to }) =>
  from === "../../target/release/JeevesControl.app" && to === "bin/JeevesControl.app"));
for (const file of ["scripts/build-control.sh", "native/Info.plist", "native/Control.entitlements"]) {
  assert.ok(fs.existsSync(path.join(root, file)), file + " missing");
}
assert.ok(pkg.dependencies && pkg.dependencies["electron-updater"]);
const web = path.join(root, "..", "web");
// The Rust embedding table is the asset list. A loose working-tree file
// must not be enough to pass validation in a Git checkout.
const repo = path.resolve(root, "../..");
const table = path.join(repo, "jeeves/src/service/assets.rs");
const entries = fs.readFileSync(table, "utf8").matchAll(/include_(?:str|bytes)!\(\s*"([^"]+)"\s*\)/g);
const assets = new Set(Array.from(entries, ([, file]) => path.resolve(path.dirname(table), file)));
const index = path.join(web, "index.html");
assert.ok(assets.has(index), "no embedded index");
for (const [, file] of fs.readFileSync(index, "utf8").matchAll(/(?:src|href)="\/([^/?"]+\.(?:js|css|svg))"/g)) {
  assert.ok(assets.has(path.join(web, file)), file + " is not served");
}
assets.add(path.join(web, "file-icons.LICENSE"));
assets.add(path.join(repo, "clients/cli/assets/model-icons.LICENSE"));
const tracked = fs.existsSync(path.join(repo, ".git")) ?
  new Set(execFileSync("git", ["ls-files", "-z", "--", "clients"], { cwd: repo, encoding: "utf8" }).split("\0")) : null;
for (const asset of assets) {
  const name = path.relative(repo, asset);
  assert.ok(fs.lstatSync(asset).isFile() && fs.statSync(asset).size, name + " missing or empty");
  if (tracked) assert.ok(tracked.has(name), name + " is untracked");
}
for (const folder of [root, web, path.join(root, "scripts"), path.join(root, "tests"), path.join(web, "tests")]) {
  for (const file of fs.readdirSync(folder).filter(name => /\.(?:m?js|cjs)$/.test(name))) {
    execFileSync(process.execPath, ["--check", path.join(folder, file)], { stdio: "inherit" });
  }
}
const js = fs.readFileSync(path.join(web, "app.js"), "utf8");
assert.match(js, /\/api\/sessions/);
assert.match(js, /\/api\/ping/);
assert.doesNotMatch(js, /Freehand|freehand/);
console.log("desktop shell checks passed");
