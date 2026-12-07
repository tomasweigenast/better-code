#!/usr/bin/env node
// Builds bc for every supported platform and lays out the npm packages:
//
//   dist/npm/better-code            @tomasweigenast/better-code (launcher)
//   dist/npm/<os>-<arch>            @tomasweigenast/better-code-<os>-<arch> (binary)
//   dist/release/bc_<v>_<os>_<arch>.tar.gz + checksums.txt (GitHub release assets)
//
// Usage: node scripts/release.mjs <version> [--publish] [--dry-run]
//   --publish   npm publish every package (platform packages first)
//   --dry-run   pass --dry-run to npm publish
// Extra npm publish flags come from $NPM_PUBLISH_FLAGS (e.g. "--provenance").

import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const SCOPE = "@tomasweigenast";
const NAME = "better-code";
// [GOOS, GOARCH, npm os, npm cpu]
const TARGETS = [
  ["darwin", "arm64", "darwin", "arm64"],
  ["darwin", "amd64", "darwin", "x64"],
  ["linux", "arm64", "linux", "arm64"],
  ["linux", "amd64", "linux", "x64"],
];

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const args = process.argv.slice(2);
const version = args.find((a) => !a.startsWith("--"))?.replace(/^v/, "");
const publish = args.includes("--publish");
const dryRun = args.includes("--dry-run");

if (!version || !/^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$/.test(version)) {
  console.error("usage: node scripts/release.mjs <version> [--publish] [--dry-run]");
  process.exit(2);
}

const run = (cmd, argv, opts = {}) => execFileSync(cmd, argv, { stdio: "inherit", cwd: root, ...opts });
const writeJSON = (file, obj) => fs.writeFileSync(file, JSON.stringify(obj, null, 2) + "\n");

const dist = path.join(root, "dist");
const npmDir = path.join(dist, "npm");
const relDir = path.join(dist, "release");
fs.rmSync(dist, { recursive: true, force: true });
fs.mkdirSync(relDir, { recursive: true });

const mainSrc = JSON.parse(fs.readFileSync(path.join(root, "npm", NAME, "package.json"), "utf8"));
const common = {
  license: mainSrc.license,
  repository: mainSrc.repository,
  homepage: mainSrc.homepage,
};

// The dashboard frontend is embedded with go:embed, so build it first.
console.log("build web dashboard (web/ -> internal/dashboard/dist)");
const npmCmd = process.platform === "win32" ? "npm.cmd" : "npm";
run(npmCmd, ["ci"], { cwd: path.join(root, "web") });
run(npmCmd, ["run", "build"], { cwd: path.join(root, "web") });
if (!fs.existsSync(path.join(root, "internal", "dashboard", "dist", "index.html"))) {
  console.error("web build did not produce internal/dashboard/dist/index.html");
  process.exit(1);
}

const optionalDependencies = {};
const checksums = [];

for (const [goos, goarch, npmOS, npmCPU] of TARGETS) {
  const pkgName = `${SCOPE}/${NAME}-${npmOS}-${npmCPU}`;
  const dir = path.join(npmDir, `${npmOS}-${npmCPU}`);
  const bin = path.join(dir, "bin", "bc");
  console.log(`build ${goos}/${goarch} -> ${pkgName}`);
  run("go", ["build", "-trimpath", "-ldflags", `-s -w -X main.version=${version}`, "-o", bin, "./cmd/bc"], {
    env: { ...process.env, CGO_ENABLED: "0", GOOS: goos, GOARCH: goarch },
  });
  fs.chmodSync(bin, 0o755);
  writeJSON(path.join(dir, "package.json"), {
    name: pkgName,
    version,
    description: `bc binary for ${npmOS}-${npmCPU} (installed by ${SCOPE}/${NAME})`,
    ...common,
    os: [npmOS],
    cpu: [npmCPU],
    files: ["bin/bc"],
    preferUnplugged: true,
  });
  fs.writeFileSync(path.join(dir, "README.md"), `Platform binary for [${SCOPE}/${NAME}](https://www.npmjs.com/package/${SCOPE}/${NAME}). Install that instead.\n`);
  fs.copyFileSync(path.join(root, "LICENSE"), path.join(dir, "LICENSE"));
  optionalDependencies[pkgName] = version;

  const tarball = `bc_${version}_${goos}_${goarch}.tar.gz`;
  run("tar", ["-czf", path.join(relDir, tarball), "-C", path.join(dir, "bin"), "bc", "-C", root, "LICENSE", "README.md"]);
  const sum = createHash("sha256").update(fs.readFileSync(path.join(relDir, tarball))).digest("hex");
  checksums.push(`${sum}  ${tarball}`);
}
fs.writeFileSync(path.join(relDir, "checksums.txt"), checksums.join("\n") + "\n");

const mainDir = path.join(npmDir, NAME);
fs.cpSync(path.join(root, "npm", NAME), mainDir, { recursive: true });
fs.chmodSync(path.join(mainDir, "bin", "bc.js"), 0o755);
writeJSON(path.join(mainDir, "package.json"), { ...mainSrc, version, optionalDependencies });
fs.copyFileSync(path.join(root, "README.md"), path.join(mainDir, "README.md"));
fs.copyFileSync(path.join(root, "LICENSE"), path.join(mainDir, "LICENSE"));

if (publish) {
  const extra = (process.env.NPM_PUBLISH_FLAGS ?? "").split(/\s+/).filter(Boolean);
  const tag = version.includes("-") ? ["--tag", "next"] : [];
  const flags = ["--access", "public", ...tag, ...extra, ...(dryRun ? ["--dry-run"] : [])];
  // Platform packages first: the launcher's optionalDependencies must resolve.
  for (const [, , npmOS, npmCPU] of TARGETS) {
    run("npm", ["publish", ...flags], { cwd: path.join(npmDir, `${npmOS}-${npmCPU}`) });
  }
  run("npm", ["publish", ...flags], { cwd: mainDir });
}

console.log(`done: ${path.relative(root, dist)}`);
