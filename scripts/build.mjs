// Builds what people install.
//
// On Windows, the installer: fetches sing-box, builds the service in release
// mode, stages both next to the app, and runs `tauri build`.
// Output: target/release/bundle/nsis/Splitwire_<version>_x64-setup.exe
//
// On Arch Linux and Omarchy, the package: runs makepkg on the working tree,
// uncommitted changes included. Extra arguments go to makepkg.
// Output: target/arch/splitwire-<version>-1-<arch>.pkg.tar.zst

import { spawnSync } from "node:child_process";
import { copyFileSync, mkdirSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const desktop = join(root, "apps", "desktop");
const staging = join(desktop, "src-tauri", "binaries");

// Arguments are fixed strings without spaces, so joining them for the shell
// (needed to run pnpm.cmd on Windows) is safe.
function run(command, args, cwd = root) {
  const line = [command, ...args].join(" ");
  console.log(`\n> ${line}`);
  const result = spawnSync(line, { cwd, stdio: "inherit", shell: true });
  if (result.status !== 0) process.exit(result.status ?? 1);
}

if (process.platform === "linux") buildArchPackage();
else buildWindowsInstaller();

function buildWindowsInstaller() {
  run("node", ["scripts/fetch-sing-box.mjs"]);
  run("cargo", ["build", "--release", "-p", "splitwire-service"]);

  mkdirSync(staging, { recursive: true });
  copyFileSync(join(root, "target", "release", "splitwire-service.exe"), join(staging, "splitwire-service.exe"));
  copyFileSync(join(root, "vendor", "sing-box", "sing-box.exe"), join(staging, "sing-box.exe"));
  copyFileSync(join(root, "vendor", "sing-box", "LICENSE"), join(staging, "sing-box-LICENSE.txt"));

  run("pnpm", ["tauri", "build", "--config", "src-tauri/tauri.bundle.json"], desktop);
}

function buildArchPackage() {
  if (spawnSync("makepkg", ["--version"]).status !== 0) {
    console.error("This builds an Arch package and needs makepkg. For other distributions, see packaging/linux/install.sh.");
    process.exit(1);
  }
  const recipe = join(root, "packaging", "arch");
  const work = join(root, "target", "arch");
  mkdirSync(work, { recursive: true });
  for (const file of readdirSync(work)) {
    if (file.endsWith(".pkg.tar.zst") || file.endsWith(".tar.gz")) rmSync(join(work, file));
  }
  for (const file of ["PKGBUILD", "splitwire.install"]) copyFileSync(join(recipe, file), join(work, file));

  // Under the name of the release's source, so makepkg doesn't download that.
  const version = readFileSync(join(recipe, "PKGBUILD"), "utf8").match(/^_version=(.+)$/m)[1];
  const name = `splitwire-${version}`;
  const files = spawnSync("git", ["ls-files", "-z", "--cached", "--others", "--exclude-standard", "--deduplicate"], {
    cwd: root,
    maxBuffer: 64 * 1024 * 1024,
  });
  const tar = spawnSync(
    "tar",
    ["--null", "--files-from=-", "--ignore-failed-read", `--transform=flags=r;s,^,${name}/,`, "-czf", join(work, `${name}.tar.gz`)],
    { cwd: root, input: files.stdout, stdio: ["pipe", "inherit", "inherit"] },
  );
  if (files.status !== 0 || tar.status !== 0) {
    console.error(`Couldn't pack the source. ${files.error?.message ?? files.stderr ?? ""}`);
    process.exit(1);
  }

  // Compile into the usual folder, so building again is quick.
  process.env.CARGO_TARGET_DIR ??= join(root, "target");
  run("makepkg", ["--force", "--cleanbuild", ...process.argv.slice(2)], work);
}
