const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { appPath } = require("../scripts/mac-dev-app");
const { selectIdentity, signingOptions } = require("../scripts/mac-dev-sign");

const first = "A".repeat(40);
const second = "B".repeat(40);
const firstLine = '  1) ' + first + ' "Apple Development: Local One"';
const secondLine = '  2) ' + second + ' "Apple Development: Local Two"';
const distribution = '  3) ' + "C".repeat(40) + ' "Developer ID Application: Production"';
const choices = [secondLine, distribution, firstLine].join("\n");
assert.equal(selectIdentity(firstLine + "\n" + distribution), first);
assert.equal(selectIdentity(choices, undefined, first.toLowerCase()), first);
assert.equal(selectIdentity(choices, first), first);
assert.throws(() => selectIdentity(choices), /JEEVES_MAC_IDENTITY/);
assert.throws(() => selectIdentity(distribution), /JEEVES_MAC_IDENTITY/);
assert.throws(() => selectIdentity(choices, undefined, "-"), /JEEVES_MAC_IDENTITY/);
assert.throws(() => selectIdentity(secondLine, first), /unavailable/);
assert.throws(() => selectIdentity(choices, first, second), /differs/);

const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "jeeves-mac-")));
try {
  const output = path.join(tmp, "output");
  fs.mkdirSync(output);
  const legacy = path.join(output, "desktop-dev-app.path");
  const pin = { path: "original/mac-arm64/Jeeves.app", identity: first };
  const target = path.join(output, pin.path);
  assert.equal(appPath(output), path.join(output, "desktop-dev/Jeeves.app"));
  fs.writeFileSync(legacy, pin.path + "\n");
  assert.equal(appPath(output), target);
  fs.unlinkSync(legacy);
  assert.equal(appPath(output, pin), target);
  fs.writeFileSync(legacy, "unexpected/Jeeves.app");
  assert.throws(() => appPath(output, pin), /pinned/);
  fs.writeFileSync(legacy, "../outside/Jeeves.app");
  assert.throws(() => appPath(output), /inside/);
  fs.symlinkSync(tmp, path.join(output, "link"));
  fs.writeFileSync(legacy, "link/Jeeves.app");
  assert.throws(() => appPath(output), /outside/);
  fs.unlinkSync(legacy);
  fs.symlinkSync(tmp, target);
  assert.throws(() => appPath(output, pin), /not the Jeeves/);

  const bin = path.join(target, "Contents/Resources/bin");
  const helper = path.join(bin, "JeevesControl.app");
  const server = signingOptions(target, path.join(bin, "jeevesd"));
  assert.deepEqual(server.additionalArguments, ["--identifier", "com.jeeves.general.jeevesd"]);
  for (const file of [helper, path.join(helper, "Contents/MacOS/JeevesControl")]) {
    const opts = signingOptions(target, file);
    assert.equal(path.basename(opts.entitlements), "Control.entitlements");
    assert.equal(opts.hardenedRuntime, true);
    assert.equal(opts.timestamp, "none");
  }
  for (const child of ["MacOS/JeevesField", "Frameworks/llama.framework", "Frameworks/libonnxruntime.dylib"]) {
    const opts = signingOptions(target, path.join(helper, "Contents", child));
    assert.equal(opts.entitlements, server.entitlements);
    assert.equal(opts.hardenedRuntime, true);
    assert.equal(opts.timestamp, "none");
  }
  for (const file of [server.entitlements, signingOptions(target, target).entitlements]) {
    assert.ok(fs.statSync(file).isFile());
  }
} finally {
  fs.rmSync(tmp, { recursive: true, force: true });
}
console.log("macOS desktop path and development signing checks passed");
