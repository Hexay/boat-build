#!/usr/bin/env node
// Runs the prebuilt binary from the platform package npm installed (see npm/build.mjs).
"use strict";
const { spawnSync } = require("node:child_process");

const platform = `${process.platform}-${process.arch}`;
const pkg = require("./platforms.json")[platform];
const exe = process.platform === "win32" ? "boat-build.exe" : "boat-build";

let bin;
try {
  bin = require.resolve(`${pkg}/bin/${exe}`);
} catch {
  console.error(
    `boat-build: no prebuilt binary for ${platform}${pkg ? ` (${pkg} not installed)` : ""}.\n` +
      "Builds exist for linux/macOS/windows on x64 and arm64. Try `npm i -g boat-build`, or build from\n" +
      "source: cargo install --git https://github.com/Hexay/boat-build"
  );
  process.exit(1);
}

// Ctrl-C reaches the binary directly (same process group); it deletes its build box before exiting.
process.on("SIGINT", () => {});
const r = spawnSync(bin, process.argv.slice(2), { stdio: "inherit" });
if (r.error) {
  console.error(`boat-build: ${r.error.message}`);
  process.exit(1);
}
if (r.signal) process.kill(process.pid, r.signal);
process.exit(r.status ?? 1);
