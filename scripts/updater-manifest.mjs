// Writes the latest.json the in-app updater reads from GitHub Releases.
// Usage:
//   node scripts/updater-manifest.mjs --version 0.2.0 --windows <setup.exe> \
//     --linux <package.pkg.tar.zst> --base-url <where both are downloaded from> \
//     [--notes-file <notes.md>] --out <latest.json>
// Each file's minisign signature must already exist next to it as <file>.sig
// (made by `tauri signer sign --app-version <version>`).

import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { basename } from "node:path";
import { parseArgs } from "node:util";

const { values } = parseArgs({
  options: {
    version: { type: "string" },
    windows: { type: "string" },
    linux: { type: "string" },
    "base-url": { type: "string" },
    "notes-file": { type: "string" },
    out: { type: "string" },
  },
});

for (const key of ["version", "windows", "linux", "base-url", "out"]) {
  if (!values[key]) {
    console.error(`Missing --${key}`);
    process.exit(1);
  }
}

function platform(file) {
  const signature = `${file}.sig`;
  if (!existsSync(signature)) {
    console.error(`No signature at ${signature}. Sign the file first.`);
    process.exit(1);
  }
  return {
    signature: readFileSync(signature, "utf8").trim(),
    url: `${values["base-url"]}/${basename(file)}`,
  };
}

const manifest = {
  version: values.version,
  notes: values["notes-file"] ? readFileSync(values["notes-file"], "utf8").trim() : "",
  pub_date: new Date().toISOString(),
  platforms: {
    "windows-x86_64": platform(values.windows),
    "linux-x86_64": platform(values.linux),
  },
};

writeFileSync(values.out, `${JSON.stringify(manifest, null, 2)}\n`);
console.log(`wrote ${values.out} for ${values.version}`);
