// Only the local developer app uses an Apple Development certificate. Never
// pick a different team, sign ad hoc, or use a distribution identity on retry.
const { execFileSync } = require("node:child_process");
const path = require("node:path");
const { build } = require("../package.json");

function selectIdentity(list, pinned, requested) {
  const valid = new Set(Array.from(list.matchAll(/^\s*\d+\) ([A-F\d]{40}) "Apple Development: /gim), m => m[1].toUpperCase()));
  const choice = requested?.trim().toUpperCase();
  if (pinned && choice && choice !== pinned) throw new Error("The requested certificate differs from the pinned Jeeves identity.");
  const identity = pinned || choice || (valid.size === 1 && [...valid][0]);
  if (!valid.has(identity)) {
    if (pinned) throw new Error("The pinned Apple Development identity is unavailable. The installed Jeeves was left intact.");
    throw new Error("Set JEEVES_MAC_IDENTITY to one Apple Development fingerprint from security find-identity -v -p codesigning.");
  }
  return identity;
}

const control = "Contents/Resources/bin/JeevesControl.app";
const server = "Contents/Resources/bin/jeevesd";

function signingOptions(app, file) {
  const rel = path.relative(app, file);
  const options = { timestamp: "none", hardenedRuntime: true };
  if (rel === server) {
    options.additionalArguments = ["--identifier", build.appId + ".jeevesd"];
    options.entitlements = path.join(__dirname, "../build/empty.plist");
  } else if (rel === control || rel === control + "/Contents/MacOS/JeevesControl") {
    options.entitlements = path.join(__dirname, "../native/Control.entitlements");
  } else if (rel.startsWith(control + "/")) {
    // The text-only decoder and nested libraries need no microphone entitlement.
    options.entitlements = path.join(__dirname, "../build/empty.plist");
  } else {
    options.entitlements = path.join(__dirname, "..", build.mac.entitlements);
  }
  return options;
}

function requirement(file) {
  const output = execFileSync("/usr/bin/codesign", ["-d", "-r-", file], { encoding: "utf8", stdio: "pipe" });
  const rule = output.match(/^designated => (.+)$/m)?.[1];
  if (!rule || /\bcdhash\b/.test(rule)) throw new Error("Expected a stable designated requirement for " + file);
  return rule;
}

function verifyIdentity(app, identity, previous) {
  for (const [file, id] of [["", build.appId], [server, build.appId + ".jeevesd"], [control, build.appId + ".control"]]) {
    const target = path.join(app, file);
    const verify = (binary, rule) => execFileSync("/usr/bin/codesign", ["--verify", "--strict", "-R=" + rule, binary]);
    verify(target, `identifier "${id}" and anchor apple generic and certificate leaf = H"${identity}"`);
    const rule = requirement(target);
    if (previous) {
      const before = path.join(previous, file);
      verify(target, requirement(before));
      verify(before, rule);
    }
  }
}

async function signDevelopmentApp(app, identity, previous) {
  // electron-builder's non-MAS selector skips Apple Development. Use the
  // exact fingerprint already matched against the valid Keychain identities.
  const { signAsync } = require("@electron/osx-sign");
  await signAsync({
    app, platform: "darwin", type: "development", identity, identityValidation: false,
    preAutoEntitlements: false, preEmbedProvisioningProfile: false, strictVerify: true,
    optionsForFile: file => signingOptions(app, file),
  });
  verifyIdentity(app, identity, previous);
  console.log(previous ? "Verified pinned signer and mutual identity across updates." : "Verified development signer.");
}

module.exports = { selectIdentity, signingOptions, signDevelopmentApp, verifyIdentity };
