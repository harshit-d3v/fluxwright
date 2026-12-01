---
name: fluxwright-browser
description: Token-efficient workflow for automating, testing, scraping, and debugging web pages with the Fluxwright MCP browser tools. Use whenever navigating URLs, interacting with forms or controls, resizing viewports, uploading files, capturing API calls, or inspecting console/network state through Fluxwright.
---

# Fluxwright Browser Workflow

Prefer compact accessibility snapshots and clean Markdown over raw HTML or screenshots.

1. **Start & inspect controls**: call `open(url)` (or `goto(url)`), then call `snapshot(interactive_only=true)` to list actionable controls with short `@eN` refs (`[ref=e1]`, ...). Use full `snapshot()` when surrounding structure or labels matter.
2. **Batch form steps**: run `fill`, `select`, `click`, `upload`, or `drag` using `@eN` refs. Call `snapshot(diff=true)` after interactions to inspect only changed nodes (`@eN` refs reset on navigation, so take a fresh `snapshot()` after page loads).
3. **Read page text cheaply**: call `markdown(main_content_only=true)` before falling back to raw `content()` or `screenshot()`.
4. **Playwright-parity UI actions**:
   - `click` accepts optional `button` (`"left"`, `"right"`, `"middle"`), `double_click: true`, and `modifiers` (`["Shift"]`, `["ControlOrMeta"]`).
   - `resize(width, height)` switches viewport breakpoints for responsive testing.
   - `upload(selector, paths)` attaches local files to `<input type="file">`.
   - `drag(source, target)` drags one element onto another.
   - Call `handle_dialog(accept, prompt_text)` **before** triggering an `alert`, `confirm`, or `prompt` so Chrome is answered without blocking.
5. **Debug & finish**: inspect `console()` and `network()`, export captured XHR/fetch requests via `export_api_calls(format="curl" | "json")` (auth headers are redacted by default), use `screenshot(annotate=true)` only when visual layout verification is needed, and call `close()` when done.
