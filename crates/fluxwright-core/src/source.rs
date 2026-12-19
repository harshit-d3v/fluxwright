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

    /// Release launch-only resources after the pool has drained.
    fn release_launch_cache(&self) {}
}

static LAUNCH_RETRIES: AtomicU64 = AtomicU64::new(0);

pub(crate) fn record_startup_retry() {
    LAUNCH_RETRIES.fetch_add(1, Ordering::Relaxed);
}

/// Local Chromium starts or blank lease preparations retried after transport loss (every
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
        Box::pin(launch_local(opts.clone(), None))
    }
}

pub(crate) struct PooledChromium {
    cache: std::sync::Mutex<Option<Arc<fluxwright_cdp::LaunchCache>>>,
}

impl Default for PooledChromium {
    fn default() -> Self {
        Self {
            cache: std::sync::Mutex::new(Some(Arc::default())),
        }
    }
}

impl BrowserSource for PooledChromium {
    fn launch(
        &self,
        opts: &LaunchOptions,
    ) -> Pin<Box<dyn Future<Output = CdpResult<Arc<CdpBrowser>>> + Send + '_>> {
        // An in-flight launch can outlast the shutdown grace period. Keep its
        // cache alive until it finishes, but never recreate it after shutdown.
        let cache = self.cache.lock().unwrap().clone();
        Box::pin(launch_local(opts.clone(), cache))
    }

    fn release_launch_cache(&self) {
        self.cache.lock().unwrap().take();
    }
}

async fn launch_local(
    opts: LaunchOptions,
    cache: Option<Arc<fluxwright_cdp::LaunchCache>>,
) -> CdpResult<Arc<CdpBrowser>> {
    match CdpBrowser::launch_cached(opts.clone(), cache.as_deref()).await {
        // The transport can also close after Browser.getVersion, during discovery
        // or auto-attach. No job has run yet. Retry this local launch only once.
        Err(
            err @ (CdpError::Launch(_) | CdpError::BrowserDead { .. } | CdpError::WebSocket(_)),
        ) => {
            record_startup_retry();
            tracing::warn!(error = %err, "chromium failed to start; retrying once");
            CdpBrowser::launch_cached(opts, cache.as_deref()).await
        }
        other => other,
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

    #[test]
    fn shutdown_releases_the_cache_after_the_last_launch() {
        let source = PooledChromium::default();
        let cache = Arc::downgrade(source.cache.lock().unwrap().as_ref().unwrap());
        let pending = source.launch(&LaunchOptions::default());
        source.release_launch_cache();
        assert!(cache.upgrade().is_some());
        drop(pending);
        assert!(cache.upgrade().is_none());
        drop(source.launch(&LaunchOptions::default()));
        assert!(source.cache.lock().unwrap().is_none());
    }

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

    #[cfg(unix)]
    #[tokio::test]
    async fn disconnect_during_discovery_retries_local_launch_once() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("chrome");
        // Chrome's pipe carries NUL-terminated JSON on descriptors 3 and 4.
        std::fs::write(
            &script,
            r#"#!/bin/bash
set -eu
IFS= read -r -d '' request <&3
[[ $request == *Browser.getVersion* ]]
printf '{"id":1,"result":{"product":"Chrome/130"}}\0' >&4
IFS= read -r -d '' request <&3
[[ $request == *Target.setDiscoverTargets* ]]
echo discovery >> "$0.calls"
"#,
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
        let opts = LaunchOptions {
            executable: Some(script),
            ..LaunchOptions::default()
        };
        let error = LocalChromium.launch(&opts).await.err().unwrap();
        assert!(matches!(error, CdpError::WebSocket(_)), "{error}");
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
