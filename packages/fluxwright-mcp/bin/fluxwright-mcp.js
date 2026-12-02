#!/usr/bin/env node
"use strict";

const { spawn } = require("node:child_process");

const PLATFORM_PACKAGES = {
  "darwin:arm64": ["fluxwright-mcp-darwin-arm64"],
  "darwin:x64": ["fluxwright-mcp-darwin-x64"],
  "linux:arm64": ["fluxwright-mcp-linux-arm64-gnu"],
  "win32:arm64": ["fluxwright-mcp-win32-arm64"],
  "win32:x64": ["fluxwright-mcp-win32-x64"],
};

function detectIsMusl() {
  if (process.platform !== "linux") return false;
  try {
    const report = process.report && typeof process.report.getReport === "function"
      ? process.report.getReport()
      : null;
    return !(report && report.header && report.header.glibcVersionRuntime);
  } catch {
    return false;
  }
}

function resolvePlatformPackages(platform, arch, isMusl = false) {
  if (platform === "linux" && arch === "x64") {
    return isMusl
      ? ["fluxwright-mcp-linux-x64-musl", "fluxwright-mcp-linux-x64-gnu"]
      : ["fluxwright-mcp-linux-x64-gnu", "fluxwright-mcp-linux-x64-musl"];
  }
  return PLATFORM_PACKAGES[`${platform}:${arch}`] || [];
}

function findBinary({
  env = process.env,
  platform = process.platform,
  arch = process.arch,
  isMusl = detectIsMusl(),
  resolveFn = require.resolve,
} = {}) {
  if (env.FLUXWRIGHT_MCP_BIN) {
    return env.FLUXWRIGHT_MCP_BIN;
  }
  const exe = platform === "win32" ? "fluxwright-mcp.exe" : "fluxwright-mcp";
  const candidates = resolvePlatformPackages(platform, arch, isMusl);
  for (const pkg of candidates) {
    try {
      return resolveFn(`${pkg}/bin/${exe}`);
    } catch {
      // Optional dependency for this platform variant wasn't installed; try fallback if any.
    }
  }
  const expected = candidates.length > 0 ? candidates.join(" or ") : `${platform}-${arch} (unsupported)`;
  throw new Error(
    `Could not find a prebuilt fluxwright-mcp binary (${expected}). ` +
      `Reinstall without --omit=optional, install from source with \`cargo install fluxwright-mcp\`, ` +
      `or set FLUXWRIGHT_MCP_BIN to the binary path.`
  );
}

function main() {
  let bin;
  try {
    bin = findBinary();
  } catch (err) {
    process.stderr.write(`${err.message}\n`);
    process.exit(1);
  }

  const child = spawn(bin, process.argv.slice(2), { stdio: "inherit" });
  const forward = (signal) => {
    if (!child.killed) {
      try {
        child.kill(signal);
      } catch {
        // Ignore if already exited.
      }
    }
  };
  process.on("SIGINT", forward);
  process.on("SIGTERM", forward);

  child.on("error", (err) => {
    process.stderr.write(`Failed to start ${bin}: ${err.message}\n`);
    process.exit(1);
  });
  child.on("exit", (code, signal) => {
    if (signal) {
      // Our own listeners would catch the re-sent signal and Node would exit 0; without them
      // the default action ends this process by the same signal the child got.
      process.removeListener("SIGINT", forward);
      process.removeListener("SIGTERM", forward);
      process.kill(process.pid, signal);
    } else {
      process.exit(code == null ? 1 : code);
    }
  });
}

if (require.main === module) {
  main();
}

module.exports = {
  detectIsMusl,
  findBinary,
  resolvePlatformPackages,
};
