// Print the latest release manifest (electron-builder update metadata) for artifacts in dist/.
const crypto = require("node:crypto");
const fs = require("node:fs");
const path = require("node:path");

const root = path.resolve(__dirname, "..");
const version = process.argv[2] || require(path.join(root, "package.json")).version;
const dist = path.join(root, "dist");
const files = fs.existsSync(dist)
  ? fs.readdirSync(dist).filter((name) => /\.(dmg|zip|exe|AppImage|deb|rpm)$/i.test(name))
  : [];
const assets = files.map((name) => {
  const data = fs.readFileSync(path.join(dist, name));
  return {
    name,
    size: data.length,
    sha512: crypto.createHash("sha512").update(data).digest("base64"),
    url: `https://github.com/ChrisVip001/Jeeves/releases/download/v${version}/${encodeURIComponent(name)}`,
  };
});
console.log(JSON.stringify({ version, releaseDate: new Date().toISOString(), assets }, null, 2));
