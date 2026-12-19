// Write-ahead UI preference and draft recovery for the General desktop shell.
const fs = require("node:fs");
const path = require("node:path");

const MAX_BYTES = 32 * 1024 * 1024;
const allowed = (key) => key.startsWith("jeeves.") || ["folded", "next", "noside"].includes(key);
const isObject = (value) => value && typeof value === "object" && !Array.isArray(value);

function read(file) {
  try {
    const data = JSON.parse(fs.readFileSync(file, "utf8"));
    return isObject(data) ? data : {};
  } catch {
    return {};
  }
}

function write(file, data) {
  const encoded = JSON.stringify(data);
  if (Buffer.byteLength(encoded) > MAX_BYTES) {
    throw new Error("Draft recovery storage exceeds 32 MB");
  }
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(`${file}.tmp`, encoded, { mode: 0o600 });
  fs.renameSync(`${file}.tmp`, file);
}

function save(file, changes) {
  const data = read(file);
  for (const [key, value] of Object.entries(changes || {})) {
    if (!allowed(key) || key.length > 200) throw new Error("Invalid UI preference key");
    if (isObject(value)) {
      data[key] = { ...(isObject(data[key]) ? data[key] : {}), ...value };
    } else {
      data[key] = value;
    }
  }
  write(file, data);
  return data;
}

function ack(file, changes) {
  const data = read(file);
  for (const [key, value] of Object.entries(changes || {})) {
    if (isObject(value) && isObject(data[key])) {
      for (const [part, entry] of Object.entries(value)) {
        if (JSON.stringify(data[key][part]) === JSON.stringify(entry)) {
          delete data[key][part];
        }
      }
      if (!Object.keys(data[key]).length) delete data[key];
    } else if (data[key] === value) {
      delete data[key];
    }
  }
  write(file, data);
  return data;
}

module.exports = { read, save, ack, allowed };
