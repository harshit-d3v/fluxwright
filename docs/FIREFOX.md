# Stock Firefox with Rust

**Experimental.** Both the Firefox API and the shared page backend may
change between releases, including when using the short feature names.

Firefox exposes an unauthenticated WebDriver BiDi control port. The launcher
accepts only numeric loopback endpoints. Other programs on the same machine
can still control the browser. Run on a trusted host or use an isolated
network namespace. Never forward this port or use a personal profile.

Build this branch with the Cargo feature `firefox` and an installed Firefox
binary. No geckodriver is required. The published 0.16.3 packages predate
this feature. In a sibling Cargo project, use these local dependencies.

```toml
[dependencies]
fluxwright = { path = "../fluxwright/crates/fluxwright", features = ["firefox"] }
tokio = { version = "1", features = ["full"] }
```

Set FLUXWRIGHT_FIREFOX to the full path of the native executable. On macOS
use the binary inside the application bundle. Set FIXTURE_URL to a local
HTTP page containing an element with the ID `ready`.

```rust
use fluxwright::{firefox::{FirefoxEngine, FirefoxOptions}, PageBackend};
use std::time::Duration;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let options = FirefoxOptions::new(std::env::var_os("FLUXWRIGHT_FIREFOX").unwrap(), true);
    let engine = FirefoxEngine::new(options, 2, 8)?;
    let url = std::env::var("FIXTURE_URL")?;
    let result = engine.run(Duration::from_secs(45), async |page| {
        page.goto(&url).await?;
        page.wait_for_selector("#ready", Duration::from_secs(5)).await?;
        page.title().await
    }).await;
    engine.shutdown(Duration::from_secs(10)).await?;
    println!("{}", result?);
    Ok(())
}
```

## Execution and isolation

Each pool slot starts one Firefox process on demand. One callback uses the
worker at a time. Each callback gets a fresh BiDi user context, a new tab
and a scoped log subscription. On success the engine unsubscribes,
removes the entire user context and checks that only its initial tab remains.
Failed setup, failed cleanup, cancellation, timeout or callback error discards
the worker. If an idle transport has closed, setup can launch one replacement
within the original deadline before invoking the callback. Callbacks never replay automatically. Use `launches()` to count
successful launches, including replacements.

Queue wait and startup count against the job deadline. Both pooled and isolated
jobs reject successful results returned after the deadline. Timeouts are
cooperative. Blocking code can delay cancellation, and side effects that already
occurred cannot be undone. Full queues return
`Error::QueueFull`. The cleanup allowance is five seconds. Shutdown closes
admission, wakes queued callers and waits for active jobs up to the supplied
grace period. On timeout the active callbacks retain their own deadlines.
Always await shutdown when done.

User contexts isolate site cookies and local storage within a process.
Use `BrowserEngine::run_isolated::<FirefoxPage, _>` for a dedicated profile
and process per job. For independent tenants, also use appropriate OS-level
isolation. The two modes share the FirefoxPage API.

## Supported surface

- PageBackend navigation waits for load. Evaluation awaits promises and
  returns a JSON representation. Script exceptions produce errors.
- Title, absolute URL, reload, viewport sizing and waiting for CSS attachment.
  Attachment alone does not guarantee an element is visible or clickable.
- Native pointer clicks on in-view CSS matches and printable text input on
  the focused element. No implicit retries or automatic scrolling.
- Viewport and document PNGs, default PDF printing, and the latest 1,000
  console entries and uncaught exceptions per category.
- The original `experimental-firefox` feature remains as a compatibility alias.

The Chromium CDP session, persistent profiles, routing, proxy rotation,
memory-based recycling, Node and Python bindings and remote server API are
outside the Firefox contract. The low-level Session API follows the installed
browser's BiDi command support. Test upgrades against the native checks and
standalone archive consumer in [browser recovery](../tests/browser-recovery/README.md).
