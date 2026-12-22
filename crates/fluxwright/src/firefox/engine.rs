//! A bounded stock Firefox pool. Each worker owns one browser, and runs at
//! most one callback at a time in a fresh WebDriver BiDi user context.
use super::{Error, FirefoxOptions, FirefoxPage, Result};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use tokio::sync::{RwLock, Semaphore, TryAcquireError};
use tokio::time::{timeout, timeout_at, Instant};

const CLEANUP: Duration = Duration::from_secs(5);

/// A pool of stock Firefox processes. Share an instance with `Arc`.
/// Use separate engines or isolated jobs across trust boundaries. A user
/// context isolates site storage but still shares a browser process.
pub struct FirefoxEngine {
    options: FirefoxOptions,
    slots: Semaphore,
    queue: Semaphore,
    active: RwLock<()>,
    idle: Mutex<Vec<FirefoxPage>>,
    launches: AtomicU64,
}

impl FirefoxEngine {
    /// Launch lazily, with at most `browsers` active jobs and `queued` waiting.
    /// A zero queue rejects excess jobs immediately.
    pub fn new(options: FirefoxOptions, browsers: usize, queued: usize) -> Result<Self> {
        if browsers == 0 || browsers > Semaphore::MAX_PERMITS || queued > Semaphore::MAX_PERMITS {
            return Err(Error::InvalidCapacity);
        }
        Ok(Self {
            options,
            slots: Semaphore::new(browsers),
            queue: Semaphore::new(queued),
            active: RwLock::new(()),
            idle: Mutex::new(Vec::new()),
            launches: AtomicU64::new(0),
        })
    }

    /// Successful process launches, including replacements.
    pub fn launches(&self) -> u64 {
        self.launches.load(Ordering::Relaxed)
    }

    /// Queueing, startup and execution share a deadline. The callback is
    /// never replayed. Failed or cancelled jobs discard their browser.
    /// A successful job gets five additional seconds for context removal.
    pub async fn run<T>(
        &self,
        budget: Duration,
        job: impl AsyncFnOnce(&FirefoxPage) -> Result<T>,
    ) -> Result<T> {
        let expired = || Error::Timeout("Firefox job".into());
        let deadline = Instant::now().checked_add(budget).ok_or_else(expired)?;
        if budget.is_zero() {
            return Err(expired());
        }
        let _slot = match self.slots.try_acquire() {
            Ok(slot) => slot,
            Err(TryAcquireError::Closed) => return Err(Error::ShuttingDown),
            Err(TryAcquireError::NoPermits) => {
                let _queued = self.queue.try_acquire().map_err(|_| Error::QueueFull)?;
                timeout_at(deadline, self.slots.acquire())
                    .await
                    .map_err(|_| expired())?
                    .map_err(|_| Error::ShuttingDown)?
            }
        };
        let _active = timeout_at(deadline, self.active.read())
            .await
            .map_err(|_| expired())?;
        if self.slots.is_closed() {
            return Err(Error::ShuttingDown);
        }
        let (mut page, context, value) = timeout_at(deadline, async {
            let mut cached = self.idle.lock().unwrap().pop();
            let (page, context) = loop {
                let reused = cached.is_some();
                let mut page = match cached.take() {
                    Some(mut page) => {
                        if !page.alive()? {
                            continue;
                        }
                        page
                    }
                    None => {
                        let page = FirefoxPage::worker(&self.options).await?;
                        self.launches.fetch_add(1, Ordering::Relaxed);
                        page
                    }
                };
                match page.begin_job().await {
                    Ok(context) => break (page, context),
                    // Only stale idle transports qualify. The next iteration
                    // has no cached worker, so a second failure propagates.
                    Err(Error::Closed) if reused => continue,
                    Err(error) => return Err(error),
                }
            };
            if Instant::now() >= deadline {
                return Err(expired());
            }
            let value = job(&page).await?;
            // A callback can finish in one poll after the timer expires.
            if Instant::now() >= deadline {
                return Err(expired());
            }
            Ok((page, context, value))
        })
        .await
        .map_err(|_| expired())??;
        timeout(CLEANUP, async {
            page.end_job(context).await?;
            {
                let mut idle = self.idle.lock().unwrap();
                if !self.slots.is_closed() {
                    idle.push(page);
                    return Ok(());
                }
            }
            page.close().await
        })
        .await
        .map_err(|_| Error::Timeout("Firefox cleanup".into()))??;
        Ok(value)
    }

    /// Reject new jobs, wake queued callers and wait for active jobs.
    /// On timeout, active callbacks retain their own deadlines and discard
    /// their browsers on return. Shutdown can safely be called again.
    pub async fn shutdown(&self, grace: Duration) -> Result<()> {
        self.slots.close();
        let drained = timeout(grace, self.active.write()).await;
        let idle = std::mem::take(&mut *self.idle.lock().unwrap());
        let results = timeout(
            CLEANUP,
            futures_util::future::join_all(idle.into_iter().map(FirefoxPage::close)),
        )
        .await
        .map_err(|_| Error::Timeout("Firefox shutdown".into()))?;
        let _guard = drained.map_err(|_| Error::Timeout("Firefox active jobs".into()))?;
        for result in results {
            result?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options() -> FirefoxOptions {
        FirefoxOptions {
            executable: "unused".into(),
            headless: true,
        }
    }

    #[tokio::test]
    #[ignore = "requires native Firefox"]
    async fn stale_idle_transport_is_replaced_before_one_callback() {
        let options = FirefoxOptions::new(std::env::var_os("FLUXWRIGHT_FIREFOX").unwrap(), true);
        let engine = FirefoxEngine::new(options, 1, 0).unwrap();
        let budget = Duration::from_secs(45);
        engine.run(budget, async |_| Ok(())).await.unwrap();
        {
            let mut idle = engine.idle.lock().unwrap();
            idle[0].disconnect();
            assert!(idle[0].alive().unwrap());
        }
        let mut calls = 0;
        engine
            .run(budget, async |_| {
                calls += 1;
                Ok(())
            })
            .await
            .unwrap();
        assert_eq!(calls, 1);
        assert_eq!(engine.launches(), 2);
        engine.shutdown(Duration::from_secs(5)).await.unwrap();
    }

    #[tokio::test]
    async fn admission_is_bounded_and_shutdown_wakes_queue() {
        assert!(FirefoxEngine::new(options(), 0, 1).is_err());
        assert!(FirefoxEngine::new(options(), usize::MAX, 1).is_err());
        let engine = FirefoxEngine::new(options(), 1, 1).unwrap();
        let _busy = engine.slots.acquire().await.unwrap();
        let submit = || engine.run(Duration::from_secs(10), async |_| Ok(()));
        assert!(matches!(
            engine.run(Duration::ZERO, async |_| Ok(())).await,
            Err(Error::Timeout(_))
        ));
        let mut first = Box::pin(submit());
        assert!(futures_util::poll!(&mut first).is_pending());
        assert!(matches!(submit().await, Err(Error::QueueFull)));
        drop(first);
        let mut next = Box::pin(submit());
        assert!(futures_util::poll!(&mut next).is_pending());
        engine.shutdown(Duration::from_secs(1)).await.unwrap();
        assert!(matches!(next.await, Err(Error::ShuttingDown)));
        assert!(matches!(submit().await, Err(Error::ShuttingDown)));
        assert_eq!(engine.launches(), 0);
    }
}
