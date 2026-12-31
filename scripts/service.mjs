// Runs the background service from source, in this terminal.
// Windows: needs an elevated terminal. Linux: asks for your password (sudo).

import { spawnSync } from "node:child_process";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");

function run(command, args) {
  const result = spawnSync(command, args, { cwd: root, stdio: "inherit" });
  if (result.error) console.error(result.error.message);
  if (result.status !== 0) process.exit(result.status ?? 1);
}

if (process.platform === "win32") {
  run("cargo", ["run", "-p", "splitwire-service", "--", "run"]);
} else {
  // Built as you, so root doesn't end up owning files in target/.
  run("cargo", ["build", "-p", "splitwire-service"]);
  const target = process.env.CARGO_TARGET_DIR ?? join(root, "target");
  run("sudo", [join(target, "debug", "splitwire-service"), "run"]);
}
