#!/usr/bin/env node
// Launcher for the native bc binary. npm installs only the platform package
// matching this machine (optionalDependencies + os/cpu); this script finds it
// and runs it with the same arguments, stdio and exit status.
"use strict";

const { spawn } = require("child_process");
const path = require("path");

const pkg = `@tomasweigenast/better-code-${process.platform}-${process.arch}`;

let bin;
try {
  bin = path.join(path.dirname(require.resolve(`${pkg}/package.json`)), "bin", "bc");
} catch {
  console.error(
    `bc: no binary for ${process.platform}-${process.arch} (missing ${pkg}).\n` +
      "Supported: darwin-arm64, darwin-x64, linux-arm64, linux-x64.\n" +
      "If your platform is supported, reinstall without --no-optional / --omit=optional."
  );
  process.exit(1);
}

const child = spawn(bin, process.argv.slice(2), { stdio: "inherit" });

// The child shares the terminal and gets terminal signals itself; forward the
// rest and never let them kill this launcher before the child exits.
for (const sig of ["SIGINT", "SIGTERM", "SIGHUP", "SIGQUIT"]) {
  process.on(sig, () => {
    if (sig === "SIGTERM" || sig === "SIGHUP") child.kill(sig);
  });
}

child.on("error", (err) => {
  console.error(`bc: cannot run ${bin}: ${err.message}`);
  process.exit(1);
});

child.on("exit", (code, signal) => {
  if (signal) {
    process.removeAllListeners(signal);
    process.kill(process.pid, signal);
    return;
  }
  process.exit(code ?? 1);
});
