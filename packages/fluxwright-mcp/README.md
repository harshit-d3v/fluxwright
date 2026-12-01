# fluxwright-mcp

Zero-Rust npm launcher for the [Fluxwright](https://github.com/harshit-d3v/fluxwright) Chromium MCP server (26 Playwright-parity browser tools, `@eN` ARIA accessibility snapshots with diffs, Markdown extraction, API/curl export, and SSRF guardrails).

## Usage

```bash
npx -y fluxwright-mcp
```

Pass `--headless` (or `FLUXWRIGHT_HEADLESS=1`) for headless mode, `--no-sandbox` (or `FLUXWRIGHT_NO_SANDBOX=1`) in containers and restricted sandboxes, `--cdp-endpoint <url>` to attach to an existing Chrome DevTools endpoint, or `--http 127.0.0.1:8088` for Streamable HTTP transport.

Requires Chrome or `chrome-headless-shell` installed locally (`FLUXWRIGHT_CHROMIUM=/path/to/chrome` overrides discovery). See [crates/fluxwright-mcp/README.md](../../crates/fluxwright-mcp/README.md) for full tool and security docs.
