use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use fluxwright_cdp::{CdpBrowser, Error as CdpError, LaunchOptions, Result as CdpResult};

/// How the engine obtains browsers. Local Chromium is the v0 implementation;
/// a remote CDP endpoint can be a second impl later.
pub trait BrowserSource: Send + Sync {
    fn launch(
        &self,
        opts: &LaunchOptions,
    ) -> Pin<Box<dyn Future<Output = CdpResult<Arc<CdpBrowser>>> + Send + '_>>;
}

static LAUNCH_RETRIES: AtomicU64 = AtomicU64::new(0);

/// Local Chromium starts that failed and were tried again, for the whole process (every
/// engine in it): `LocalChromium` holds no state of its own.
pub fn launch_retry_count() -> u64 {
    LAUNCH_RETRIES.load(Ordering::Relaxed)
}

pub struct LocalChromium;

impl BrowserSource for LocalChromium {
    fn launch(
        &self,
        opts: &LaunchOptions,
    ) -> Pin<Box<dyn Future<Output = CdpResult<Arc<CdpBrowser>>> + Send + '_>> {
        let opts = opts.clone();
        Box::pin(async move {
            match CdpBrowser::launch(opts.clone()).await {
                // A busy machine sometimes loses a Chrome while it starts (its DevTools connection
                // closes before the first reply). One more start beats failing the job.
                Err(err @ (CdpError::Launch(_) | CdpError::BrowserDead { .. })) => {
                    LAUNCH_RETRIES.fetch_add(1, Ordering::Relaxed);
                    tracing::warn!(error = %err, "chromium failed to start; retrying once");
                    CdpBrowser::launch(opts).await
                }
                other => other,
            }
        })
    }
}

/// Obtains browsers by connecting to an external CDP endpoint (e.g. `ws://...` or `http://...`).
pub struct RemoteCdp {
    endpoint_url: String,
}

impl RemoteCdp {
    pub fn new(endpoint_url: impl Into<String>) -> Self {
        Self {
            endpoint_url: endpoint_url.into(),
        }
    }
}

impl BrowserSource for RemoteCdp {
    fn launch(
        &self,
        _opts: &LaunchOptions,
    ) -> Pin<Box<dyn Future<Output = CdpResult<Arc<CdpBrowser>>> + Send + '_>> {
        Box::pin(async move { CdpBrowser::connect(&self.endpoint_url).await })
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[cfg(unix)]
    #[tokio::test]
    async fn killed_before_version_preserves_retry_and_launch_limit() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("chrome");
        std::fs::write(&script, "#!/bin/sh\necho x >> \"$0.calls\"\nkill -9 $$\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
        let opts = LaunchOptions {
            executable: Some(script),
            ..LaunchOptions::default()
        };
        let err = LocalChromium.launch(&opts).await.err().unwrap();
        assert!(matches!(err, CdpError::BrowserDead { pid } if pid > 0));
        assert!(err.is_retryable());
        let calls = std::fs::read_to_string(dir.path().join("chrome.calls")).unwrap();
        assert_eq!(calls.lines().count(), 2);
    }

    #[tokio::test]
    async fn launch_retry_is_counted() {
        let before = launch_retry_count();
        let opts = LaunchOptions {
            executable: Some(PathBuf::from("/nonexistent/fluxwright-no-chrome")),
            ..LaunchOptions::default()
        };
        let res = LocalChromium.launch(&opts).await;
        assert!(matches!(res, Err(CdpError::Launch(_))));
        assert!(launch_retry_count() >= before + 1);
    }
}
