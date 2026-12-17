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
    #[error("browser does not support isolated browser contexts")]
    IsolatedContextUnsupported,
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
            Error::Cdp(e) => match e {
                fluxwright_cdp::Error::Timeout { what, .. } => timeout_is_infrastructure(what),
                fluxwright_cdp::Error::Command { method, message } => {
                    method == "Page.navigate" && message.starts_with("net::ERR_")
                }
                e => e.is_retryable(),
            },
            _ => false,
        }
    }
}

/// A timeout counts against the fleet when the browser did not answer a command (`what` is the
/// CDP method, such as `Target.createBrowserContext`) or a page did not load (navigation, load
/// state). Waits a job chose (a selector, a function, a URL) time out because of the job.
fn timeout_is_infrastructure(what: &str) -> bool {
    let cdp_method = what.starts_with(|c: char| c.is_ascii_uppercase())
        && what.contains('.')
        && !what.contains(char::is_whitespace);
    cdp_method
        || what.starts_with("navigation to ")
        || what.starts_with("frame navigation to ")
        || what.starts_with("wait_for_load_state")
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
            cdp(fluxwright_cdp::Error::timeout("Target.createBrowserContext", 30_000)),
            cdp(fluxwright_cdp::Error::timeout("navigation to https://a.example/ (Load)", 30_000)),
            cdp(fluxwright_cdp::Error::timeout("wait_for_load_state (NetworkIdle)", 30_000)),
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
            // Waits the job chose: a selector, a function, a URL.
            cdp(fluxwright_cdp::Error::timeout("#missing (last: detached)", 5_000)),
            cdp(fluxwright_cdp::Error::timeout("Button.primary (last: hidden)", 5_000)),
            cdp(fluxwright_cdp::Error::timeout("wait_for_function", 5_000)),
            cdp(fluxwright_cdp::Error::timeout("URL matching (current: about:blank)", 5_000)),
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
