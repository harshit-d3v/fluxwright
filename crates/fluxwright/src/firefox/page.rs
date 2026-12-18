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
