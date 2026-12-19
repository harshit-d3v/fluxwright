use super::{Error, Firefox, Result, Session};
use crate::PageBackend;
use serde_json::Value;
use std::path::Path;

/// A dedicated Firefox process and its first tab. This experimental adapter
/// owns its session and profile. It does not join the Chromium pool.
pub struct FirefoxPage {
    session: Session,
    context: String,
    browser: Firefox,
}

impl FirefoxPage {
    /// Start an independent Firefox process with a fresh profile.
    pub async fn launch(exe: &Path, headless: bool) -> Result<Self> {
        let browser = Firefox::launch(exe, headless).await?;
        let opened = async {
            let session = Session::connect(browser.ws_url()).await?;
            let context = session.first_context().await?;
            session
                .send(
                    "session.subscribe",
                    serde_json::json!({
                        "events":["log.entryAdded"], "contexts":[&context]
                    }),
                )
                .await?;
            Ok((session, context))
        }
        .await;
        match opened {
            Ok((session, context)) => Ok(Self {
                session,
                context,
                browser,
            }),
            Err(err) => {
                browser.close().await;
                Err(err)
            }
        }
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

    /// Click the center of an in-view element using a native BiDi pointer.
    /// The selector is CSS. No automatic wait, scrolling or retries.
    pub async fn click(&self, selector: &str) -> Result<()> {
        let found = self.session.send("browsingContext.locateNodes", serde_json::json!({
            "context": self.context, "locator": {"type":"css", "value":selector}, "maxNodeCount":1
        })).await?;
        let id = found["nodes"][0]["sharedId"]
            .as_str()
            .ok_or(Error::NoElement)?;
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
pub struct FirefoxOptions {
    pub executable: std::path::PathBuf,
    pub headless: bool,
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
