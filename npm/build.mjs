// Builds the npm packages from release binaries.
//
//   node npm/build.mjs <bins-dir> <version> <out-dir>
//
// <bins-dir>/<rust-target>/boat-build[.exe] → <out-dir>/<platform package>/ (one per binary, os/cpu-gated) plus
// <out-dir>/boat-build/ (launcher + optionalDependencies on all of them). npm installs only the matching one.
import { chmodSync, copyFileSync, existsSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

// Rust target → [process.platform, process.arch, npm package name]. npm's spam filter rejected "*-win32-x64"
// for boat-estimate, hence "windows-x64".
const TARGETS = {
  "x86_64-unknown-linux-musl": ["linux", "x64", "boat-build-linux-x64"],
  "aarch64-unknown-linux-musl": ["linux", "arm64", "boat-build-linux-arm64"],
  "x86_64-apple-darwin": ["darwin", "x64", "boat-build-darwin-x64"],
  "aarch64-apple-darwin": ["darwin", "arm64", "boat-build-darwin-arm64"],
  "x86_64-pc-windows-msvc": ["win32", "x64", "boat-build-windows-x64"],
  "aarch64-pc-windows-msvc": ["win32", "arm64", "boat-build-win32-arm64"],
};

const [binsDir, version, outDir] = process.argv.slice(2);
if (!binsDir || !/^\d+\.\d+\.\d+/.test(version ?? "") || !outDir) {
  console.error("usage: node npm/build.mjs <bins-dir> <version> <out-dir>");
  process.exit(1);
}

const here = dirname(fileURLToPath(import.meta.url));
const common = {
  version,
  license: "MIT",
  repository: { type: "git", url: "git+https://github.com/Hexay/boat-build.git" },
  homepage: "https://github.com/Hexay/boat-build",
};
const writeJson = (path, obj) => writeFileSync(path, JSON.stringify(obj, null, 2) + "\n");

rmSync(outDir, { recursive: true, force: true });
const optional = {};
const platforms = {};
for (const [target, [os, cpu, name]] of Object.entries(TARGETS)) {
  const exe = os === "win32" ? "boat-build.exe" : "boat-build";
  const src = join(binsDir, target, exe);
  if (!existsSync(src)) throw new Error(`missing ${src}`);
  platforms[`${os}-${cpu}`] = name;
  const dir = join(outDir, name);
  mkdirSync(join(dir, "bin"), { recursive: true });
  copyFileSync(src, join(dir, "bin", exe));
  chmodSync(join(dir, "bin", exe), 0o755);
  writeJson(join(dir, "package.json"), {
    name,
    description: `boat-build binary for ${os}-${cpu}`,
    ...common,
    os: [os],
    cpu: [cpu],
    files: ["bin"],
  });
  optional[name] = version;
}

const main = join(outDir, "boat-build");
mkdirSync(join(main, "bin"), { recursive: true });
copyFileSync(join(here, "launcher.js"), join(main, "bin", "boat-build.js"));
chmodSync(join(main, "bin", "boat-build.js"), 0o755);
writeJson(join(main, "bin", "platforms.json"), platforms);
copyFileSync(join(here, "..", "README.md"), join(main, "README.md"));
writeJson(join(main, "package.json"), {
  name: "boat-build",
  description: "Build boat.dev saved snapshots from a Dockerfile, with a step cache (unofficial)",
  ...common,
  keywords: ["boat", "dockerfile", "sandbox", "snapshot", "vm", "agents", "cli"],
  bin: { "boat-build": "bin/boat-build.js" },
  files: ["bin"],
  engines: { node: ">=16" },
  optionalDependencies: optional,
});
console.log(`${Object.keys(optional).length + 1} packages for ${version} in ${outDir}`);
