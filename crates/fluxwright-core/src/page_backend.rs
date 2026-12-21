//! Experimental opt-in contract for page operations shared by independent transports.
use crate::PageLease;
use serde_json::Value;
use std::future::Future;

/// A live page owned by a caller. This interface does not imply
/// shared scheduling, isolation, interception, retries or lifecycle management.
/// Implementations retain their native error types.
pub trait PageBackend: Sync {
    type Error: std::error::Error + Send + Sync + 'static;

    /// Navigate to an absolute URL and wait for load.
    fn goto(&self, url: &str) -> impl Future<Output = Result<(), Self::Error>> + Send;

    /// Evaluate an expression, awaiting promises. Use JSON-compatible values.
    fn evaluate(&self, expression: &str)
        -> impl Future<Output = Result<Value, Self::Error>> + Send;

    /// Capture the visible viewport as a PNG.
    fn screenshot(&self) -> impl Future<Output = Result<Vec<u8>, Self::Error>> + Send;
}

impl PageBackend for PageLease {
    type Error = crate::Error;

    async fn goto(&self, url: &str) -> crate::Result<()> {
        PageLease::goto(self, url).await
    }

    async fn evaluate(&self, expression: &str) -> crate::Result<Value> {
        PageLease::evaluate(self, expression).await
    }

    async fn screenshot(&self) -> crate::Result<Vec<u8>> {
        PageLease::screenshot(self).await
    }
}

/// Optional document exports. Each backend uses its own default print layout.
/// This is separate from PageBackend so viewport-only implementations remain valid.
pub trait DocumentBackend: PageBackend {
    /// Capture the entire document as a PNG.
    fn full_page_screenshot(&self) -> impl Future<Output = Result<Vec<u8>, Self::Error>> + Send;

    /// Print the document to a PDF without an interactive print dialog.
    fn default_pdf(&self) -> impl Future<Output = Result<Vec<u8>, Self::Error>> + Send;
}

impl DocumentBackend for PageLease {
    async fn full_page_screenshot(&self) -> crate::Result<Vec<u8>> {
        self.screenshot_full_page().await
    }

    async fn default_pdf(&self) -> crate::Result<Vec<u8>> {
        self.pdf(&Default::default()).await
    }
}

/// A dedicated page with an owned browser lifecycle. Dropping the page
/// or its open future must also release resources on cancellation.
pub trait IsolatedPage: PageBackend + Sized + Send {
    type Options: Send;
    fn open(options: Self::Options) -> impl Future<Output = Result<Self, Self::Error>> + Send;
    fn close(self) -> impl Future<Output = Result<(), Self::Error>> + Send;
}

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum IsolatedError<E> {
    #[error("isolated page deadline exceeded")]
    Timeout,
    #[error("isolated page backend failed: {0}")]
    Backend(#[source] E),
    #[error("isolated page cleanup failed: {0}")]
    Cleanup(#[source] E),
    #[error("isolated page cleanup exceeded five seconds")]
    CleanupTimeout,
}

impl crate::Engine {
    /// One-shot job with an independent browser. Opening and executing share a deadline.
    /// Cleanup has its own five-second allowance. A job failure takes
    /// precedence over cleanup errors. No Chromium pool or retry is involved.
    pub async fn run_isolated<P, T>(
        options: P::Options,
        budget: std::time::Duration,
        job: impl AsyncFnOnce(&P) -> Result<T, P::Error>,
    ) -> Result<T, IsolatedError<P::Error>>
    where
        P: IsolatedPage,
    {
        use tokio::time::{timeout, timeout_at, Duration, Instant};
        let deadline = Instant::now()
            .checked_add(budget)
            .ok_or(IsolatedError::Timeout)?;
        if budget.is_zero() {
            return Err(IsolatedError::Timeout);
        }
        let page = timeout_at(deadline, P::open(options))
            .await
            .map_err(|_| IsolatedError::Timeout)?
            .map_err(IsolatedError::Backend)?;
        // Tokio polls the inner future first. A slow poll can finish after
        // the deadline without yielding, during either startup or the job.
        let result = timeout_at(deadline, async {
            if Instant::now() >= deadline {
                return Err(IsolatedError::Timeout);
            }
            let value = job(&page).await.map_err(IsolatedError::Backend)?;
            if Instant::now() >= deadline {
                return Err(IsolatedError::Timeout);
            }
            Ok(value)
        })
        .await
        .unwrap_or(Err(IsolatedError::Timeout));
        let cleanup = timeout(Duration::from_secs(5), page.close())
            .await
            .map_err(|_| IsolatedError::CleanupTimeout)
            .and_then(|r| r.map_err(IsolatedError::Cleanup));
        let value = result?;
        cleanup?;
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Error;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    use std::time::Duration;

    struct Probe(Arc<AtomicUsize>, bool);
    impl Drop for Probe {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    impl PageBackend for Probe {
        type Error = Error;
        async fn goto(&self, _: &str) -> Result<(), Error> {
            Ok(())
        }
        async fn evaluate(&self, _: &str) -> Result<Value, Error> {
            Ok(Value::Null)
        }
        async fn screenshot(&self) -> Result<Vec<u8>, Error> {
            Ok(vec![])
        }
    }
    impl IsolatedPage for Probe {
        type Options = (Arc<AtomicUsize>, bool);
        async fn open((events, fail_close): Self::Options) -> Result<Self, Error> {
            events.fetch_add(100, Ordering::SeqCst);
            Ok(Self(events, fail_close))
        }
        async fn close(self) -> Result<(), Error> {
            self.0.fetch_add(10, Ordering::SeqCst);
            if self.1 {
                Err(Error::other("close"))
            } else {
                Ok(())
            }
        }
    }
    #[tokio::test]
    async fn isolated_deadline_closes_page_and_zero_budget_never_opens() {
        let events = Arc::new(AtomicUsize::new(0));
        for interval in [Duration::ZERO, Duration::from_millis(15)] {
            let result = crate::Engine::run_isolated::<Probe, ()>(
                (events.clone(), false),
                interval,
                async |_| std::future::pending().await,
            )
            .await;
            assert!(matches!(result, Err(IsolatedError::Timeout)));
            assert_eq!(
                events.load(Ordering::SeqCst),
                if interval.is_zero() { 0 } else { 111 }
            );
        }
    }
    #[tokio::test]
    async fn isolated_late_ready_result_times_out_and_closes() {
        let events = Arc::new(AtomicUsize::new(0));
        let result = crate::Engine::run_isolated::<Probe, ()>(
            (events.clone(), false),
            Duration::from_millis(20),
            async |_| {
                // A single slow poll can return Ready without yielding to the timer.
                std::thread::sleep(Duration::from_millis(30));
                Ok(())
            },
        )
        .await;
        assert!(matches!(result, Err(IsolatedError::Timeout)), "{result:?}");
        assert_eq!(events.load(Ordering::SeqCst), 111);
    }

    #[tokio::test]
    async fn isolated_job_error_has_priority_over_cleanup_error() {
        for fail_job in [false, true] {
            let events = Arc::new(AtomicUsize::new(0));
            let result = crate::Engine::run_isolated::<Probe, ()>(
                (events.clone(), true),
                Duration::from_secs(1),
                async |_| {
                    if fail_job {
                        Err(Error::other("job"))
                    } else {
                        Ok(())
                    }
                },
            )
            .await;
            if fail_job {
                assert!(matches!(result, Err(IsolatedError::Backend(_))));
            } else {
                assert!(matches!(result, Err(IsolatedError::Cleanup(_))));
            }
            assert_eq!(events.load(Ordering::SeqCst), 111);
        }
    }
}
