use super::{Error, Firefox, Result, Session};
use crate::PageBackend;
use serde_json::Value;
use std::path::Path;

/// One Firefox tab. Isolated launches own their profile. Pooled jobs use
/// a temporary user context in a worker owned by the Firefox engine.
pub struct FirefoxPage {
    session: Session,
    context: String,
    browser: Firefox,
}

pub(super) struct JobContext {
    user: String,
    subscription: String,
    anchor: String,
}

fn field(value: &Value, key: &str, method: &str) -> Result<String> {
    value[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| Error::Command {
            method: method.into(),
            error: "invalid response".into(),
            message: format!("missing {key}"),
        })
}

impl FirefoxPage {
    pub(super) fn alive(&mut self) -> Result<bool> {
        Ok(self
            .browser
            .child
            .try_wait()
            .map_err(Error::Cleanup)?
            .is_none())
    }

    pub(super) async fn worker(options: &FirefoxOptions) -> Result<Self> {
        Self::open_worker(&options.executable, options.headless).await
    }

    async fn open_worker(exe: &Path, headless: bool) -> Result<Self> {
        // On Windows a placeholder initial tab sometimes never becomes
        // usable. Replace that launch once, before any callback or input.
        let mut replace = cfg!(windows);
        loop {
            let browser = Firefox::launch(exe, headless).await?;
            let session = Session::connect(browser.ws_url()).await?;
            let context = if replace {
                match tokio::time::timeout(
                    std::time::Duration::from_secs(5),
                    session.first_context(),
                )
                .await
                {
                    Ok(context) => context?,
                    Err(_) => {
                        drop(session);
                        browser.try_close().await?;
                        replace = false;
                        continue;
                    }
                }
            } else {
                session.first_context().await?
            };
            return Ok(Self {
                session,
                context,
                browser,
            });
        }
    }

    #[cfg(test)]
    pub(super) fn disconnect(&self) {
        for task in &self.session.tasks {
            task.abort();
        }
        self.session.pending.close();
    }

    pub(super) async fn begin_job(&mut self) -> Result<JobContext> {
        use serde_json::json;
        let create = "browser.createUserContext";
        let user = field(
            &self.session.send(create, json!({})).await?,
            "userContext",
            create,
        )?;
        let tab = "browsingContext.create";
        let reply = self
            .session
            .send(tab, json!({"type":"tab","userContext":user}))
            .await?;
        let context = field(&reply, "context", tab)?;
        let anchor = std::mem::replace(&mut self.context, context);
        *self.session.logs.lock().unwrap() = Default::default();
        let subscribe = "session.subscribe";
        let reply = self
            .session
            .send(
                subscribe,
                json!({
                    "events":["log.entryAdded"],"contexts":[self.context]
                }),
            )
            .await?;
        let subscription = field(&reply, "subscription", subscribe)?;
        Ok(JobContext {
            user,
            subscription,
            anchor,
        })
    }

    pub(super) async fn end_job(&mut self, job: JobContext) -> Result<()> {
        use serde_json::json;
        self.session
            .send(
                "session.unsubscribe",
                json!({"subscriptions":[job.subscription]}),
            )
            .await?;
        self.session
            .send("browser.removeUserContext", json!({"userContext":job.user}))
            .await?;
        let tree = self
            .session
            .send("browsingContext.getTree", json!({"maxDepth":0}))
            .await?;
        if tree["contexts"].as_array().map(Vec::len) != Some(1)
            || tree["contexts"][0]["context"] != job.anchor
        {
            return Err(Error::Cleanup(std::io::Error::other(
                "unexpected Firefox tabs after cleanup",
            )));
        }
        self.context = job.anchor;
        *self.session.logs.lock().unwrap() = Default::default();
        Ok(())
    }

    /// Start an independent Firefox process with a fresh profile.
    pub async fn launch(exe: &Path, headless: bool) -> Result<Self> {
        let page = Self::open_worker(exe, headless).await?;
        if let Err(error) = page
            .session
            .send(
                "session.subscribe",
                serde_json::json!({
                    "events":["log.entryAdded"], "contexts":[&page.context]
                }),
            )
            .await
        {
            page.browser.close().await;
            return Err(error);
        }
        Ok(page)
    }

    /// Snapshot of the last 1000 console entries in this page's subscription.
    pub fn console_messages(&self) -> Vec<crate::ConsoleMessage> {
        self.session
            .logs
            .lock()
            .unwrap()
            .console
            .iter()
            .cloned()
            .collect()
    }

    /// Snapshot of the last 1000 uncaught JavaScript exceptions.
    pub fn page_errors(&self) -> Vec<crate::PageError> {
        self.session
            .logs
            .lock()
            .unwrap()
            .errors
            .iter()
            .cloned()
            .collect()
    }

    /// Current document title.
    pub async fn title(&self) -> Result<String> {
        self.string_property("document.title").await
    }

    /// Absolute URL of the current document.
    pub async fn url(&self) -> Result<String> {
        self.string_property("location.href").await
    }

    async fn string_property(&self, expression: &str) -> Result<String> {
        self.evaluate(expression)
            .await?
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| Error::Evaluation(format!("{expression} did not return a string")))
    }

    /// Reload the current document and wait for the load event.
    pub async fn reload(&self) -> Result<()> {
        self.session
            .send(
                "browsingContext.reload",
                serde_json::json!({
                    "context": self.context, "wait":"complete"
                }),
            )
            .await
            .map(drop)
    }

    /// Resize the current tab's viewport in CSS pixels.
    pub async fn set_viewport_size(&self, width: u32, height: u32) -> Result<()> {
        self.session
            .send(
                "browsingContext.setViewport",
                serde_json::json!({
                    "context": self.context, "viewport":{"width":width, "height":height}
                }),
            )
            .await
            .map(drop)
    }

    /// Wait for an attached element matching a CSS selector. This does not
    /// guarantee visibility or actionability. Invalid selectors fail immediately.
    pub async fn wait_for_selector(
        &self,
        selector: &str,
        budget: std::time::Duration,
    ) -> Result<()> {
        let expired = || Error::Timeout("Firefox selector".into());
        let deadline = tokio::time::Instant::now()
            .checked_add(budget)
            .ok_or_else(expired)?;
        if budget.is_zero() {
            return Err(expired());
        }
        tokio::time::timeout_at(deadline, async {
            loop {
                match self.locate(selector).await {
                    Ok(_) => return Ok(()),
                    Err(Error::NoElement) => {
                        tokio::time::sleep(std::time::Duration::from_millis(50)).await
                    }
                    Err(err) => return Err(err),
                }
            }
        })
        .await
        .map_err(|_| expired())?
    }

    async fn locate(&self, selector: &str) -> Result<String> {
        let found = self.session.send("browsingContext.locateNodes", serde_json::json!({
            "context": self.context, "locator": {"type":"css", "value":selector}, "maxNodeCount":1
        })).await?;
        found["nodes"][0]["sharedId"]
            .as_str()
            .map(str::to_owned)
            .ok_or(Error::NoElement)
    }

    /// Click the center of an in-view element using a native BiDi pointer.
    /// The selector is CSS. No automatic wait, scrolling or retries.
    pub async fn click(&self, selector: &str) -> Result<()> {
        let id = self.locate(selector).await?;
        self.actions(serde_json::json!({
            "type":"pointer", "id":"mouse", "parameters":{"pointerType":"mouse"},
            "actions":[
                {"type":"pointerMove","x":0,"y":0,"duration":0,
                 "origin":{"type":"element","element":{"sharedId":id}}},
                {"type":"pointerDown","button":0},
                {"type":"pointerUp","button":0}
            ]
        }))
        .await
    }

    /// Type printable text into the focused control. This does not clear it.
    /// Reject control and WebDriver special keys before sending any actions.
    pub async fn type_text(&self, text: &str) -> Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        let mut keys = Vec::new();
        for c in text.chars() {
            if c.is_control() || ('\u{e000}'..='\u{f8ff}').contains(&c) {
                return Err(Error::UnsupportedKey);
            }
            keys.push(serde_json::json!({"type":"keyDown", "value":c}));
            keys.push(serde_json::json!({"type":"keyUp", "value":c}));
        }
        self.actions(serde_json::json!({"type":"key","id":"keyboard","actions":keys}))
            .await
    }

    async fn actions(&self, source: Value) -> Result<()> {
        let result = self
            .session
            .send(
                "input.performActions",
                serde_json::json!({
                    "context":self.context, "actions":[source]
                }),
            )
            .await;
        // Clear pressed input state on failure and drop the per-source
        // cancellation list after successful sequences.
        let release = self
            .session
            .send(
                "input.releaseActions",
                serde_json::json!({
                    "context":self.context
                }),
            )
            .await;
        result.and(release).map(drop)
    }

    /// Capture the entire document as PNG, including off-screen content.
    pub async fn full_page_screenshot(&self) -> Result<Vec<u8>> {
        self.session.full_page_screenshot(&self.context).await
    }

    /// Print this document to PDF with the browser's default print settings.
    pub async fn pdf(&self) -> Result<Vec<u8>> {
        self.session.pdf(&self.context).await
    }

    /// Clean up the browser even when ending its BiDi session fails.
    pub async fn close(self) -> Result<()> {
        let result = self.session.end().await;
        drop(self.session);
        let cleanup = self.browser.try_close().await;
        result.and(cleanup)
    }
}

impl PageBackend for FirefoxPage {
    type Error = Error;

    async fn goto(&self, url: &str) -> Result<()> {
        self.session.navigate(&self.context, url).await
    }

    async fn evaluate(&self, expression: &str) -> Result<Value> {
        self.session.evaluate(&self.context, expression).await
    }

    async fn screenshot(&self) -> Result<Vec<u8>> {
        self.session.screenshot(&self.context).await
    }
}

impl crate::DocumentBackend for FirefoxPage {
    async fn full_page_screenshot(&self) -> Result<Vec<u8>> {
        FirefoxPage::full_page_screenshot(self).await
    }

    async fn default_pdf(&self) -> Result<Vec<u8>> {
        self.pdf().await
    }
}

/// Launch options for an isolated Firefox job.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct FirefoxOptions {
    pub executable: std::path::PathBuf,
    pub headless: bool,
}

impl FirefoxOptions {
    /// Use the specified stock Firefox executable and display mode.
    pub fn new(executable: impl Into<std::path::PathBuf>, headless: bool) -> Self {
        Self {
            executable: executable.into(),
            headless,
        }
    }
}

impl crate::IsolatedPage for FirefoxPage {
    type Options = FirefoxOptions;

    async fn open(options: FirefoxOptions) -> Result<Self> {
        Self::launch(&options.executable, options.headless).await
    }

    async fn close(self) -> Result<()> {
        FirefoxPage::close(self).await
    }
}
