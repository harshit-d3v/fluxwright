import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

export const TARGETS = [
  {
    target: "x86_64-pc-windows-msvc",
    name: "fluxwright-mcp-win32-x64",
    os: ["win32"],
    cpu: ["x64"],
    bin: "fluxwright-mcp.exe",
  },
  {
    target: "aarch64-pc-windows-msvc",
    name: "fluxwright-mcp-win32-arm64",
    os: ["win32"],
    cpu: ["arm64"],
    bin: "fluxwright-mcp.exe",
  },
  {
    target: "aarch64-apple-darwin",
    name: "fluxwright-mcp-darwin-arm64",
    os: ["darwin"],
    cpu: ["arm64"],
    bin: "fluxwright-mcp",
  },
  {
    target: "x86_64-apple-darwin",
    name: "fluxwright-mcp-darwin-x64",
    os: ["darwin"],
    cpu: ["x64"],
    bin: "fluxwright-mcp",
  },
  {
    target: "x86_64-unknown-linux-gnu",
    name: "fluxwright-mcp-linux-x64-gnu",
    os: ["linux"],
    cpu: ["x64"],
    libc: ["glibc"],
    bin: "fluxwright-mcp",
  },
  {
    target: "x86_64-unknown-linux-musl",
    name: "fluxwright-mcp-linux-x64-musl",
    os: ["linux"],
    cpu: ["x64"],
    libc: ["musl"],
    bin: "fluxwright-mcp",
  },
  {
    target: "aarch64-unknown-linux-gnu",
    name: "fluxwright-mcp-linux-arm64-gnu",
    os: ["linux"],
    cpu: ["arm64"],
    libc: ["glibc"],
    bin: "fluxwright-mcp",
  },
];

export function stageNpmPackages({ artifactsDir, outDir, rootPkg }) {
  const version = rootPkg.version;
  const staged = [];

  for (const spec of TARGETS) {
    const srcBin = path.join(artifactsDir, spec.target, spec.bin);
    if (!fs.existsSync(srcBin)) {
      throw new Error(`Missing extracted binary for ${spec.target}: ${srcBin}`);
    }

    const pkgDir = path.join(outDir, spec.name);
    const binDir = path.join(pkgDir, "bin");
    fs.mkdirSync(binDir, { recursive: true });

    const dstBin = path.join(binDir, spec.bin);
    fs.copyFileSync(srcBin, dstBin);
    if (!spec.bin.endsWith(".exe")) {
      fs.chmodSync(dstBin, 0o755);
    }

    const manifest = {
      name: spec.name,
      version,
      description: `Prebuilt ${spec.target} binary for fluxwright-mcp`,
      os: spec.os,
      cpu: spec.cpu,
      ...(spec.libc ? { libc: spec.libc } : {}),
      files: ["bin/"],
      repository: rootPkg.repository,
      homepage: rootPkg.homepage,
      bugs: rootPkg.bugs,
      author: rootPkg.author,
      license: rootPkg.license,
      engines: rootPkg.engines,
      publishConfig: { access: "public" },
    };
    fs.writeFileSync(
      path.join(pkgDir, "package.json"),
      `${JSON.stringify(manifest, null, 2)}\n`
    );
    staged.push({ name: spec.name, version, pkgDir, binPath: dstBin });
  }
  return staged;
}

function parseArgs(argv) {
  const opts = {};
  for (let i = 0; i < argv.length; i += 2) {
    const key = argv[i];
    const val = argv[i + 1];
    if (!val) throw new Error(`Missing value for ${key}`);
    if (key === "--artifacts") opts.artifactsDir = val;
    else if (key === "--out") opts.outDir = val;
    else throw new Error(`Unknown option: ${key}`);
  }
  if (!opts.artifactsDir || !opts.outDir) {
    throw new Error("Usage: node stage-npm.mjs --artifacts <dir> --out <dir>");
  }
  return opts;
}

if (process.argv[1] && path.resolve(process.argv[1]) === path.resolve(fileURLToPath(import.meta.url))) {
  const pkgPath = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "package.json");
  const rootPkg = JSON.parse(fs.readFileSync(pkgPath, "utf8"));
  const { artifactsDir, outDir } = parseArgs(process.argv.slice(2));
  const staged = stageNpmPackages({ artifactsDir, outDir, rootPkg });
  console.log(`Staged ${staged.length} platform packages at v${rootPkg.version}`);
}
