// Shared by server and client components: keep pure data and static JSX only.

export const SECTIONS = [
  { href: "#features", label: "Capabilities" },
  { href: "#how", label: "Architecture" },
  { href: "#code", label: "Code" },
  { href: "#benchmarks", label: "Benchmarks" },
  { href: "#install", label: "Install" },
  { href: "#scope", label: "Scope" },
];

export const GITHUB = "https://github.com/harshit-d3v/fluxwright";
export const CRATES = "https://crates.io/crates/fluxwright";
export const NPM = "https://www.npmjs.com/package/fluxwright";
export const PYPI = "https://pypi.org/project/fluxwright/";
export const RELEASES = "https://github.com/harshit-d3v/fluxwright/releases";
// Keep this on the latest published stable release, not an unreleased workspace version.
export const RELEASE_TAG = "v0.16.3";
export const RELEASE_URL = `${RELEASES}/tag/${RELEASE_TAG}`;
export const RUST_VERSION_REQUIREMENT = RELEASE_TAG.slice(1).split(".").slice(0, 2).join(".");
export const GHCR = "https://github.com/harshit-d3v/fluxwright/pkgs/container/fluxwright";
export const SERVER_DOCS = "https://github.com/harshit-d3v/fluxwright/blob/main/docs/SERVER.md";
export const CLUSTER_DOCS = "https://github.com/harshit-d3v/fluxwright/blob/main/docs/CLUSTER.md";
export const MIGRATION_DOCS = "https://github.com/harshit-d3v/fluxwright/blob/main/docs/MIGRATION.md";
export const COMPARE_DOCS = "https://github.com/harshit-d3v/fluxwright/blob/main/docs/COMPETITIVE_ANALYSIS.md";
export const DEPLOY_DOCS = "https://github.com/harshit-d3v/fluxwright/tree/main/deploy";

export function Logo() {
  return (
    <svg className="logo" viewBox="0 0 32 32" aria-hidden="true" focusable="false">
      <rect width="32" height="32" rx="7" className="logo-bg" />
      <rect x="6" y="7" width="5" height="5" rx="1.2" className="logo-on" />
      <rect x="13.5" y="7" width="5" height="5" rx="1.2" className="logo-on" />
      <rect x="21" y="7" width="5" height="5" rx="1.2" className="logo-off" />
      <rect x="6" y="14" width="5" height="5" rx="1.2" className="logo-on" />
      <rect x="13.5" y="14" width="5" height="5" rx="1.2" className="logo-off" />
      <rect x="21" y="14" width="5" height="5" rx="1.2" className="logo-off" />
      <rect x="6" y="21" width="5" height="5" rx="1.2" className="logo-on" />
      <rect x="13.5" y="21" width="5" height="5" rx="1.2" className="logo-on" />
      <rect x="21" y="21" width="5" height="5" rx="1.2" className="logo-on" />
    </svg>
  );
}
