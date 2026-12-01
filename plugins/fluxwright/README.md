# Fluxwright Plugin for Claude

High-concurrency local Chromium browser automation for Claude (`fluxwright-mcp` over stdio plus the `fluxwright-browser` workflow skill). Drive live web pages, test responsive UI flows, inspect accessibility trees with short `@eN` refs and incremental diffs, extract clean Markdown, capture API requests as redacted JSON or `curl`, handle file uploads and dialogs, and isolate every session in its own clean browser context.

## Installation

### From the Fluxwright Marketplace

```text
/plugin marketplace add harshit-d3v/fluxwright
/plugin install fluxwright@fluxwright
```

### Local Development / Prebuilt Binary

Test directly from a local checkout:

```bash
claude --plugin-dir ./plugins/fluxwright
```

If you already built `fluxwright-mcp` locally with Cargo (`cargo install --path crates/fluxwright-mcp`), set `FLUXWRIGHT_MCP_BIN` or adjust `"command"` to `"fluxwright-mcp"`. Pass `--headless` (or `FLUXWRIGHT_HEADLESS=1`) for headless browser windows, `--no-sandbox` (or `FLUXWRIGHT_NO_SANDBOX=1`) in containers and restricted sandboxes, or `--cdp-endpoint <URL>` to attach to an existing Chrome DevTools session.

## Requirements

- Chrome or `chrome-headless-shell` installed locally (`FLUXWRIGHT_CHROMIUM` overrides binary lookup).
- Node.js 18+ when launching via `npx -y fluxwright-mcp`.

## Tools (26)

- **Navigation & Context**: `open`, `goto`, `back`, `forward`, `tabs`, `resize`, `close`
- **AI Inspection**: `snapshot` (`@eN` refs + `diff=true`), `markdown` (`main_content_only`), `title`, `content`, `screenshot` (`annotate=true`)
- **Interactions**: `click` (`button`, `double_click`, `modifiers`), `hover`, `fill`, `press`, `select`, `upload`, `drag`, `scroll`, `wait_for`, `handle_dialog`
- **Diagnostics**: `console`, `network`, `export_api_calls`

## Security & Data Handling

Fluxwright runs entirely locally on your machine with zero remote telemetry or third-party cloud forwarding. URL navigation (`open`, `goto`, `tabs`) enforces SSRF protection (`http://`, `https://`, and `about:blank` only; `file://`, `chrome://`, and link-local metadata addresses such as `169.254.169.254` are blocked unless `FLUXWRIGHT_MCP_ANY_URL=1` is set). Network exports (`export_api_calls`) redact `Authorization`, `Cookie`, and token headers by default.
