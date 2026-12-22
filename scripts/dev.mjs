#!/usr/bin/env node
// Installs the working tree as the local bc, without a release: builds the web
// dashboard and bc, swaps the binary of the globally installed npm platform
// package and restarts the daemon (running sessions are resumed).
//
// Usage: node scripts/dev.mjs [--no-web] [--force]
//   --no-web   skip the web build (only Go changed)
//   --force    restart even while plan stages or headless agents run (they
//              are interrupted: only interactive sessions are resumed)
// Back to the release: npm install -g @tomasweigenast/better-code

import { execFileSync } from "node:child_process";
import fs from "node:fs";
import { createRequire } from "node:module";
import path from "node:path";
import { fileURLToPath } from "node:url";

const SCOPE = "@tomasweigenast";
const NAME = "better-code";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const args = process.argv.slice(2);
const noWeb = args.includes("--no-web");
const force = args.includes("--force");

const run = (cmd, argv, opts = {}) => execFileSync(cmd, argv, { stdio: "inherit", cwd: root, ...opts });
const out = (cmd, argv, opts = {}) =>
  execFileSync(cmd, argv, { cwd: root, encoding: "utf8", stdio: ["ignore", "pipe", "ignore"], ...opts }).trim();
const tryOut = (cmd, argv) => {
  try {
    return out(cmd, argv);
  } catch {
    return "";
  }
};

// Find the installed platform binary the way the npm launcher does.
const pkg = `${SCOPE}/${NAME}-${process.platform}-${process.arch}`;
const globalRoot = out("npm", ["root", "-g"]);
let target;
try {
  const req = createRequire(path.join(globalRoot, SCOPE, NAME, "package.json"));
  target = path.join(path.dirname(req.resolve(`${pkg}/package.json`, { paths: [path.join(globalRoot, SCOPE, NAME), globalRoot] })), "bin", "bc");
} catch {
  console.error(`dev: ${pkg} is not installed globally; run npm install -g ${SCOPE}/${NAME} first`);
  process.exit(1);
}

if (!noWeb) {
  console.log("build web dashboard (web/ -> internal/dashboard/dist)");
  const web = path.join(root, "web");
  if (!fs.existsSync(path.join(web, "node_modules"))) run("npm", ["ci"], { cwd: web });
  run("npm", ["run", "build"], { cwd: web });
}

const base = (tryOut("git", ["describe", "--tags", "--abbrev=0"]) || "v0.0.0").replace(/^v/, "");
const sha = tryOut("git", ["rev-parse", "--short", "HEAD"]) || "nogit";
const dirty = tryOut("git", ["status", "--porcelain"]) ? ".dirty" : "";
const stamp = new Date().toISOString().replace(/\D/g, "").slice(0, 14);
const version = `${base}-dev.${sha}${dirty}.${stamp}`;

// A restart resumes interactive sessions but interrupts running plan stages
// and headless agents: leave those alone unless --force. Asked with the
// installed bc, before the swap: a newer bc would restart the daemon itself.
const busy = [];
const planLs = tryOut(target, ["plan", "ls"]);
for (const line of planLs.split("\n").slice(1)) {
  if (/\b\d+ running\b/.test(line)) busy.push(`plan ${line.trim().split(/\s+/)[0]}`);
}
const agentsLs = tryOut(target, ["agents", "ls"]);
for (const line of agentsLs.split("\n").slice(1)) {
  if (line.trim()) busy.push(`agent ${line.trim().split(/\s+/)[0]}`);
}

// Build next to the target and rename over it: writing over a signed binary in
// place gets it killed on macOS.
const tmp = path.join(path.dirname(target), `.bc-dev-${process.pid}`);
console.log(`build bc ${version}`);
try {
  run("go", ["build", "-trimpath", "-ldflags", `-X main.version=${version}`, "-o", tmp, "./cmd/bc"]);
  fs.chmodSync(tmp, 0o755);
  fs.renameSync(tmp, target);
} catch (err) {
  fs.rmSync(tmp, { force: true });
  throw err;
}
console.log(`installed ${target}`);

if (busy.length && !force) {
  console.log(`bc ${version} installed; daemon NOT restarted, still running: ${busy.join(", ")}`);
  console.log("run `bc daemon restart` once they finish (or rerun with --force)");
} else {
  run(target, ["daemon", "restart"]);
  console.log(`bc ${version}`);
}
