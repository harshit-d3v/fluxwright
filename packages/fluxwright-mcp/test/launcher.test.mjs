import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import { createRequire } from "node:module";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import { stageNpmPackages, TARGETS } from "../scripts/stage-npm.mjs";

const require = createRequire(import.meta.url);
const { findBinary, resolvePlatformPackages } = require("../bin/fluxwright-mcp.js");

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const pkgRoot = path.resolve(__dirname, "..");

test("resolvePlatformPackages covers all 7 release targets", () => {
  assert.deepEqual(resolvePlatformPackages("win32", "x64"), ["fluxwright-mcp-win32-x64"]);
  assert.deepEqual(resolvePlatformPackages("win32", "arm64"), ["fluxwright-mcp-win32-arm64"]);
  assert.deepEqual(resolvePlatformPackages("darwin", "arm64"), ["fluxwright-mcp-darwin-arm64"]);
  assert.deepEqual(resolvePlatformPackages("darwin", "x64"), ["fluxwright-mcp-darwin-x64"]);
  assert.deepEqual(resolvePlatformPackages("linux", "arm64"), ["fluxwright-mcp-linux-arm64-gnu"]);
  assert.deepEqual(resolvePlatformPackages("linux", "x64", false), [
    "fluxwright-mcp-linux-x64-gnu",
    "fluxwright-mcp-linux-x64-musl",
  ]);
  assert.deepEqual(resolvePlatformPackages("linux", "x64", true), [
    "fluxwright-mcp-linux-x64-musl",
    "fluxwright-mcp-linux-x64-gnu",
  ]);
  assert.deepEqual(resolvePlatformPackages("freebsd", "x64"), []);
});

test("findBinary honors FLUXWRIGHT_MCP_BIN and throws clear error when absent", () => {
  assert.equal(findBinary({ env: { FLUXWRIGHT_MCP_BIN: "/custom/bin" } }), "/custom/bin");
  assert.equal(
    findBinary({
      env: {},
      platform: "darwin",
      arch: "arm64",
      resolveFn: (id) => (id === "fluxwright-mcp-darwin-arm64/bin/fluxwright-mcp" ? "/ok/bin" : null),
    }),
    "/ok/bin"
  );
  assert.throws(
    () =>
      findBinary({
        env: {},
        platform: "win32",
        arch: "x64",
        resolveFn: () => {
          throw new Error("not found");
        },
      }),
    /fluxwright-mcp-win32-x64/
  );
});

test("launcher forwards arguments and exit code via FLUXWRIGHT_MCP_BIN", () => {
  const launcher = path.join(pkgRoot, "bin", "fluxwright-mcp.js");
  const res = spawnSync(
    process.execPath,
    [launcher, "-e", "process.stdout.write(process.argv.slice(1).join(','));process.exit(7)", "a", "b"],
    {
      env: { ...process.env, FLUXWRIGHT_MCP_BIN: process.execPath },
      encoding: "utf8",
    }
  );
  assert.equal(res.status, 7);
  assert.equal(res.stdout, "a,b");
});

test("stageNpmPackages produces all optionalDependencies manifests", () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "fw-mcp-stage-"));
  try {
    const artifactsDir = path.join(tmp, "artifacts");
    const outDir = path.join(tmp, "out");
    for (const spec of TARGETS) {
      const dir = path.join(artifactsDir, spec.target);
      fs.mkdirSync(dir, { recursive: true });
      fs.writeFileSync(path.join(dir, spec.bin), "stub");
    }
    const rootPkg = JSON.parse(fs.readFileSync(path.join(pkgRoot, "package.json"), "utf8"));
    const staged = stageNpmPackages({ artifactsDir, outDir, rootPkg });
    assert.equal(staged.length, Object.keys(rootPkg.optionalDependencies).length);

    for (const item of staged) {
      assert.equal(rootPkg.optionalDependencies[item.name], rootPkg.version);
      assert.ok(fs.existsSync(item.binPath));
      const manifest = JSON.parse(fs.readFileSync(path.join(item.pkgDir, "package.json"), "utf8"));
      assert.equal(manifest.version, rootPkg.version);
      assert.equal(manifest.license, "Apache-2.0");
    }
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});
