use thiserror::Error;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Error)]
pub enum Error {
    #[error(transparent)]
    Cdp(#[from] fluxwright_cdp::Error),
    #[error("admission queue is full")]
    QueueFull,
    #[error("timed out waiting to acquire a page lease")]
    AcquireTimeout,
    #[error("job timed out")]
    JobTimeout,
    #[error("engine is shut down")]
    ShuttingDown,
    #[error("{0}")]
    Other(String),
}

impl Error {
    pub fn is_retryable(&self) -> bool {
        matches!(self, Error::Cdp(e) if e.is_retryable())
    }

    pub fn is_timeout(&self) -> bool {
        match self {
            Error::AcquireTimeout | Error::JobTimeout => true,
            Error::Cdp(e) => e.is_timeout(),
            _ => false,
        }
    }

    /// Whether this failure says something about the browser, the network or the proxy rather
    /// than the job's own steps (a missing selector, a script that threw), so it should count
    /// against fleet health: adaptive concurrency and proxy cooldown.
    pub fn is_infrastructure(&self) -> bool {
        match self {
            Error::Cdp(e) => {
                e.is_retryable()
                    || e.is_timeout()
                    || matches!(
                        e,
                        fluxwright_cdp::Error::Command { method, message }
                            if method == "Page.navigate" && message.starts_with("net::ERR_")
                    )
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_browser_network_and_proxy_failures_are_infrastructure() {
        let cdp = Error::Cdp;
        for infra in [
            cdp(fluxwright_cdp::Error::BrowserDead { pid: 1 }),
            cdp(fluxwright_cdp::Error::WebSocket("closed".into())),
            cdp(fluxwright_cdp::Error::timeout("Page.navigate", 30_000)),
            cdp(fluxwright_cdp::Error::Command {
                method: "Page.navigate".into(),
                message: "net::ERR_PROXY_CONNECTION_FAILED at https://a.example/".into(),
            }),
        ] {
            assert!(infra.is_infrastructure(), "{infra}");
        }
        for own in [
            cdp(fluxwright_cdp::Error::NotActionable {
                selector: "#missing".into(),
                reason: "timeout".into(),
            }),
            cdp(fluxwright_cdp::Error::JavaScript("TypeError".into())),
            cdp(fluxwright_cdp::Error::Command {
                method: "Runtime.evaluate".into(),
                message: "net::ERR_ in a message".into(),
            }),
            Error::JobTimeout,
            Error::Other("expected title".into()),
        ] {
            assert!(!own.is_infrastructure(), "{own}");
        }
    }
}
