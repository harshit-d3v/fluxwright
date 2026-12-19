//! **Experimental**. The Firefox API may change between releases.
//! WebDriver BiDi client for a stock Firefox, with no geckodriver: launch Firefox, open a BiDi
//! session over its WebSocket, and send commands. Use [FirefoxEngine] for pooled
//! jobs or [crate::BrowserEngine::run_isolated] for a dedicated process per job.
//!
//! Message shapes follow what Firefox 160 sent (draft PR #193): `script.evaluate` needs
//! `awaitPromise`, and an exception the script threw is a *successful* reply whose
//! `result.type` is `"exception"`.

use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Map, Value};
use std::io::{BufRead, BufReader, Read};
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;

const LAUNCH_TIMEOUT: Duration = Duration::from_secs(30);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("invalid Firefox pool capacity")]
    InvalidCapacity,
    #[error("Firefox queue full")]
    QueueFull,
    #[error("Firefox engine is shutting down")]
    ShuttingDown,
    #[error("no matching element")]
    NoElement,
    #[error("control and WebDriver special keys are not text")]
    UnsupportedKey,
    #[error("launching Firefox: {0}")]
    Launch(String),
    #[error("Firefox cleanup: {0}")]
    Cleanup(#[source] std::io::Error),
    #[error("BiDi WebSocket: {0}")]
    Socket(String),
    #[error("{method} failed: {error}: {message}")]
    Command {
        method: String,
        error: String,
        message: String,
    },
    #[error("evaluation threw: {0}")]
    Evaluation(String),
    #[error("{0} timed out")]
    Timeout(String),
    #[error("BiDi connection closed")]
    Closed,
}

pub type Result<T> = std::result::Result<T, Error>;

#[cfg(windows)]
mod windows;

struct Profile {
    dir: Option<tempfile::TempDir>,
    #[cfg(windows)]
    job: Option<std::os::windows::io::OwnedHandle>,
}

impl Profile {
    async fn close(mut self) -> std::io::Result<()> {
        let dir = self.dir.take().unwrap();
        #[cfg(windows)]
        let job = self.job.take();
        #[cfg(windows)]
        return tokio::task::spawn_blocking(move || windows::remove(dir, job))
            .await
            .map_err(std::io::Error::other)?;
        #[cfg(not(windows))]
        dir.close()
    }
}

#[cfg(windows)]
impl Drop for Profile {
    fn drop(&mut self) {
        // Cancellation must drain the process tree as well as the profile.
        if let Some(dir) = self.dir.take() {
            let job = self.job.take();
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn_blocking(move || {
                    let _ = windows::remove(dir, job);
                });
            } else {
                let _ = windows::remove(dir, job);
            }
        }
    }
}

// Arm immediately after spawn, before the first await. The group remains
// ours even if Firefox exits before one of its differently named helpers.
#[cfg(unix)]
struct ProcessGroup(Option<libc::pid_t>);

#[cfg(unix)]
impl ProcessGroup {
    fn terminate(&mut self) -> std::io::Result<()> {
        if let Some(id) = self.0 {
            // SAFETY: this is the positive PID of the child we placed in
            // a new group with process_group(0), never our own group.
            if unsafe { libc::killpg(id, libc::SIGKILL) } != 0 {
                let error = std::io::Error::last_os_error();
                if error.raw_os_error() != Some(libc::ESRCH) {
                    return Err(error);
                }
            }
            self.0 = None;
        }
        Ok(())
    }
}

#[cfg(unix)]
impl Drop for ProcessGroup {
    fn drop(&mut self) {
        let _ = self.terminate();
    }
}

/// A Firefox process serving WebDriver BiDi on a loopback port, with a throwaway profile.
pub struct Firefox {
    #[cfg(unix)]
    group: ProcessGroup,
    child: Child,
    ws_url: String,
    profile: Profile,
}

// An inherited Windows pipe writer can outlive Firefox. A blocking read
// owned by Tokio would then hold up shutdown even after task cancellation.
// Bound the amount of stderr retained during discovery and keep draining
// after the banner so a full diagnostic pipe cannot block the browser.
fn stderr_lines(stderr: std::io::PipeReader) -> std::io::Result<mpsc::Receiver<String>> {
    let (tx, rx) = mpsc::channel(16);
    std::thread::Builder::new()
        .name("firefox-stderr".into())
        .spawn(move || {
            let mut reader = BufReader::new(stderr);
            let mut line = Vec::new();
            while !tx.is_closed() {
                line.clear();
                match reader.by_ref().take(8192).read_until(b'\n', &mut line) {
                    Ok(0) | Err(_) => return,
                    Ok(_) => {}
                }
                if tx
                    .blocking_send(String::from_utf8_lossy(&line).trim_end().to_owned())
                    .is_err()
                {
                    break;
                }
            }
            let _ = std::io::copy(&mut reader, &mut std::io::sink());
        })?;
    Ok(rx)
}

fn loopback_endpoint(url: &str) -> Result<String> {
    let addr = url
        .strip_prefix("ws://")
        .and_then(|s| {
            s.strip_suffix('/')
                .unwrap_or(s)
                .parse::<std::net::SocketAddr>()
                .ok()
        })
        .filter(|a| a.ip().is_loopback() && a.port() != 0)
        .ok_or_else(|| Error::Launch("expected a numeric loopback BiDi endpoint".into()))?;
    Ok(format!("ws://{addr}"))
}

async fn endpoint(child: &mut Child, mut lines: mpsc::Receiver<String>) -> Result<String> {
    let mut seen = std::collections::VecDeque::with_capacity(16);
    let deadline = tokio::time::sleep(LAUNCH_TIMEOUT);
    tokio::pin!(deadline);
    let reason = loop {
        tokio::select! {
            biased;
            _ = &mut deadline => break format!("no BiDi WebSocket within {} s", LAUNCH_TIMEOUT.as_secs()),
            status = child.wait() => break format!("Firefox exited before BiDi started ({status:?})"),
            line = lines.recv() => {
                let Some(line) = line else { break "Firefox closed stderr before BiDi started".into() };
                if let Some(url) = line.strip_prefix("WebDriver BiDi listening on ") {
                    return loopback_endpoint(url.trim());
                }
                if seen.len() == 16 { seen.pop_front(); }
                seen.push_back(line);
            }
        }
    };
    Err(Error::Launch(format!(
        "{reason}: {}",
        Vec::from(seen).join(" | ")
    )))
}

impl Firefox {
    /// Starts `exe` and waits for the line it prints on stderr with its BiDi WebSocket URL
    /// (`WebDriver BiDi listening on ws://127.0.0.1:<port>`; port 0 picks a free one).
    pub async fn launch(exe: &Path, headless: bool) -> Result<Self> {
        let profile = tempfile::Builder::new()
            .prefix(&format!("fluxwright-{}-firefox-", std::process::id()))
            .tempdir()
            .map_err(|e| Error::Launch(format!("profile folder: {e}")))?;
        // Firefox on Windows can expose a blank startup window to BiDi
        // before the first real tab exists. These UI placeholders are not
        // useful in a headless, throwaway profile.
        #[cfg(windows)]
        if headless {
            std::fs::write(
                profile.path().join("user.js"),
                r#"user_pref("browser.startup.blankWindow", false);
user_pref("browser.startup.preXulSkeletonUI", false);
"#,
            )
            .map_err(|e| Error::Launch(format!("Firefox startup preferences: {e}")))?;
        }
        let mut cmd = Command::new(exe);
        // Firefox writes remote-settings-startup-bundle files before
        // session setup. Scope only the child, including cancelled starts.
        #[cfg(target_os = "linux")]
        {
            let scratch = profile.path().join("tmp");
            std::fs::create_dir(&scratch)
                .map_err(|e| Error::Launch(format!("Firefox temporary directory: {e}")))?;
            cmd.env("TMPDIR", scratch);
        }
        if headless {
            cmd.arg("--headless");
        }
        let (reader, writer) = std::io::pipe().map_err(|e| Error::Launch(e.to_string()))?;
        let lines = stderr_lines(reader).map_err(|e| Error::Launch(e.to_string()))?;
        cmd.arg("--new-instance")
            .arg("--remote-debugging-port=0")
            .arg("--profile")
            .arg(profile.path())
            .arg("about:blank")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(writer)
            .kill_on_drop(true);

        #[cfg(unix)]
        cmd.process_group(0);
        let mut child = cmd
            .spawn()
            .map_err(|e| Error::Launch(format!("{}: {e}", exe.display())))?;
        #[cfg(unix)]
        let mut group = ProcessGroup(Some(
            child.id().expect("freshly spawned Firefox") as libc::pid_t
        ));
        drop(cmd);
        #[cfg(windows)]
        let job = windows::contain(&child)
            .map_err(|e| Error::Launch(format!("Firefox process job: {e}")))?;
        let profile = Profile {
            dir: Some(profile),
            #[cfg(windows)]
            job: Some(job),
        };
        let ws_url = match endpoint(&mut child, lines).await {
            Ok(url) => url,
            Err(error) => {
                // Reap before dropping the profile on a failed handshake.
                #[cfg(unix)]
                let _ = group.terminate();
                let _ = child.kill().await;
                return Err(error);
            }
        };
        // On Windows the remote agent advertises its socket while the
        // window is still being constructed. Starting session.new then can
        // leave that session with a permanently null browsing context.
        // Still require an actual ID from getTree before using the page.
        #[cfg(windows)]
        tokio::time::sleep(Duration::from_millis(500)).await;
        Ok(Self {
            #[cfg(unix)]
            group,
            child,
            ws_url,
            profile,
        })
    }

    /// The `ws://` URL of Firefox's BiDi server.
    pub fn ws_url(&self) -> &str {
        &self.ws_url
    }

    /// Ends Firefox, then removes its profile. Dropping a `Firefox` also kills it.
    pub async fn close(self) {
        let _ = self.try_close().await;
    }

    /// Reap the process before releasing the owned profile, reporting failures.
    pub async fn try_close(mut self) -> Result<()> {
        #[cfg(unix)]
        {
            self.group.terminate().map_err(Error::Cleanup)?;
            self.child.wait().await.map_err(Error::Cleanup)?;
        }
        #[cfg(not(unix))]
        if self.child.try_wait().map_err(Error::Cleanup)?.is_none() {
            self.child.kill().await.map_err(Error::Cleanup)?;
        }
        self.profile.close().await.map_err(Error::Cleanup)
    }
}

type Replies = HashMap<u64, oneshot::Sender<Value>>;

// None means the transport has closed. Keep registration and shutdown under
// the same lock so nothing can register a waiter after the transport closes.
struct Pending(Mutex<Option<Replies>>);

impl Pending {
    fn open() -> Self {
        Self(Mutex::new(Some(HashMap::new())))
    }

    fn register(&self, id: u64, tx: oneshot::Sender<Value>) -> Result<PendingCommand<'_>> {
        self.0
            .lock()
            .unwrap()
            .as_mut()
            .ok_or(Error::Closed)?
            .insert(id, tx);
        Ok(PendingCommand { pending: self, id })
    }

    fn remove(&self, id: u64) -> Option<oneshot::Sender<Value>> {
        self.0.lock().unwrap().as_mut()?.remove(&id)
    }

    fn close(&self) {
        let replies = self.0.lock().unwrap().take();
        drop(replies);
    }
}

struct PendingCommand<'a> {
    pending: &'a Pending,
    id: u64,
}

impl Drop for PendingCommand<'_> {
    fn drop(&mut self) {
        let _ = self.pending.remove(self.id);
    }
}

/// Keep bounded snapshots for the subscribed page. Never block the
/// transport reader waiting on a user event handler.
#[derive(Default)]
struct PageLogs {
    console: std::collections::VecDeque<crate::ConsoleMessage>,
    errors: std::collections::VecDeque<crate::PageError>,
}

impl PageLogs {
    fn record(&mut self, params: &Value) {
        const LIMIT: usize = 1000;
        let text = params["text"].as_str().unwrap_or_default();
        match params["type"].as_str() {
            Some("console") => {
                let method = params["method"].as_str().unwrap_or("log");
                let kind = if method == "warn" { "warning" } else { method };
                if self.console.len() == LIMIT {
                    self.console.pop_front();
                }
                self.console.push_back(crate::ConsoleMessage {
                    kind: kind.into(),
                    text: text.into(),
                });
            }
            Some("javascript") => {
                let (name, message) = text
                    .split_once(": ")
                    .filter(|(name, _)| name.ends_with("Error"))
                    .unwrap_or(("", text));
                let stack = params["stackTrace"]["callFrames"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|f| {
                        format!(
                            "{}@{}:{}:{}",
                            f["functionName"].as_str().unwrap_or_default(),
                            f["url"].as_str().unwrap_or_default(),
                            f["lineNumber"].as_u64().unwrap_or(0) + 1,
                            f["columnNumber"].as_u64().unwrap_or(0) + 1
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                if self.errors.len() == LIMIT {
                    self.errors.pop_front();
                }
                self.errors.push_back(crate::PageError {
                    name: name.into(),
                    message: message.into(),
                    stack,
                });
            }
            _ => {}
        }
    }
}

/// A WebDriver BiDi session on one WebSocket connection.
pub struct Session {
    logs: Arc<Mutex<PageLogs>>,
    out: mpsc::UnboundedSender<Message>,
    pending: Arc<Pending>,
    next_id: AtomicU64,
    tasks: [tokio::task::JoinHandle<()>; 2],
}

impl Drop for Session {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

impl Session {
    /// Opens `<ws_url>/session` and starts a session (`session.new`). The handshake carries no
    /// Origin header, which Firefox would refuse.
    pub async fn connect(ws_url: &str) -> Result<Self> {
        let (socket, _) = tokio::time::timeout(
            COMMAND_TIMEOUT,
            tokio_tungstenite::connect_async(format!("{ws_url}/session")),
        )
        .await
        .map_err(|_| Error::Timeout("BiDi handshake".into()))?
        .map_err(|e| Error::Socket(e.to_string()))?;
        let (mut sink, mut source) = socket.split();
        let (out, mut out_rx) = mpsc::unbounded_channel::<Message>();
        let pending = Arc::new(Pending::open());
        let writer_pending = pending.clone();
        let writer = tokio::spawn(async move {
            while let Some(msg) = out_rx.recv().await {
                if sink.send(msg).await.is_err() {
                    break;
                }
            }
            writer_pending.close();
        });
        let routes = pending.clone();
        let logs = Arc::new(Mutex::new(PageLogs::default()));
        let events = logs.clone();
        let reader = tokio::spawn(async move {
            while let Some(Ok(msg)) = source.next().await {
                let text = match msg {
                    Message::Text(text) => text,
                    Message::Close(_) => break,
                    _ => continue,
                };
                let Ok(reply) = serde_json::from_str::<Value>(&text) else {
                    continue;
                };
                if reply["type"] == "event" {
                    if reply["method"] == "log.entryAdded" {
                        events.lock().unwrap().record(&reply["params"]);
                    }
                    continue;
                }
                let Some(id) = reply.get("id").and_then(Value::as_u64) else {
                    continue;
                };
                if let Some(tx) = routes.remove(id) {
                    let _ = tx.send(reply);
                }
            }
            // Dropping the senders fails every waiting command with `Closed`.
            routes.close();
        });
        let session = Self {
            logs,
            out,
            pending,
            next_id: AtomicU64::new(1),
            tasks: [writer, reader],
        };
        session
            .send("session.new", json!({ "capabilities": {} }))
            .await?;
        Ok(session)
    }

    /// Sends a command and returns its `result`; an error reply is `Error::Command`.
    pub async fn send(&self, method: &str, params: Value) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        let _pending = self.pending.register(id, tx)?;
        let msg = json!({ "id": id, "method": method, "params": params });
        if self
            .out
            .send(Message::Text(msg.to_string().into()))
            .is_err()
        {
            return Err(Error::Closed);
        }
        let reply = match tokio::time::timeout(COMMAND_TIMEOUT, rx).await {
            Ok(Ok(reply)) => reply,
            Ok(Err(_)) => return Err(Error::Closed),
            Err(_) => return Err(Error::Timeout(method.to_string())),
        };
        if reply["type"] == "success" {
            return Ok(reply["result"].clone());
        }
        Err(Error::Command {
            method: method.to_string(),
            error: reply["error"]
                .as_str()
                .unwrap_or("unknown error")
                .to_string(),
            message: reply["message"].as_str().unwrap_or_default().to_string(),
        })
    }

    /// The first top-level browsing context: Firefox's initial tab.
    pub async fn first_context(&self) -> Result<String> {
        // On Windows session.new may complete while Firefox still exposes a
        // placeholder tab. Only poll readiness, never replay a user command.
        tokio::time::timeout(COMMAND_TIMEOUT, async {
            loop {
                let tree = self
                    .send("browsingContext.getTree", json!({"maxDepth": 0}))
                    .await?;
                if let Some(id) = Self::initial_tab(&tree)? {
                    return Ok(id.to_owned());
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .map_err(|_| Error::Timeout("browsingContext.getTree".into()))?
    }

    fn initial_tab(tree: &Value) -> Result<Option<&str>> {
        if let Some(tabs) = tree["contexts"].as_array() {
            match tabs.first().map(|tab| tab.get("context")) {
                None | Some(Some(Value::Null)) => return Ok(None),
                Some(Some(Value::String(id))) if !id.is_empty() => return Ok(Some(id)),
                _ => {}
            }
        }
        Err(Error::Command {
            method: "browsingContext.getTree".into(),
            error: "invalid initial browsing context".into(),
            message: tree.to_string(),
        })
    }

    /// Navigates `context` to `url` and waits for its load event.
    pub async fn navigate(&self, context: &str, url: &str) -> Result<()> {
        self.send(
            "browsingContext.navigate",
            json!({ "context": context, "url": url, "wait": "complete" }),
        )
        .await
        .map(drop)
    }

    /// Evaluates `expression` in `context`, awaiting a promise, and returns its value as JSON.
    /// An exception the script threw is `Error::Evaluation` with its text.
    pub async fn evaluate(&self, context: &str, expression: &str) -> Result<Value> {
        let res = self
            .send(
                "script.evaluate",
                json!({
                    "expression": expression,
                    "target": { "context": context },
                    "awaitPromise": true,
                }),
            )
            .await?;
        if res["type"] == "exception" {
            let text = res["exceptionDetails"]["text"]
                .as_str()
                .unwrap_or("exception");
            return Err(Error::Evaluation(text.to_string()));
        }
        Ok(remote_value_to_json(&res["result"]))
    }

    /// A PNG of `context`'s viewport.
    pub async fn screenshot(&self, context: &str) -> Result<Vec<u8>> {
        let res = self
            .send(
                "browsingContext.captureScreenshot",
                json!({ "context": context }),
            )
            .await?;
        decode_screenshot(&res)
    }

    /// Capture the entire document, including content below the viewport.
    pub async fn full_page_screenshot(&self, context: &str) -> Result<Vec<u8>> {
        let res = self
            .send(
                "browsingContext.captureScreenshot",
                json!({ "context": context, "origin": "document" }),
            )
            .await?;
        decode_screenshot(&res)
    }

    /// Print with Firefox's WebDriver BiDi defaults, without a system dialog.
    pub async fn pdf(&self, context: &str) -> Result<Vec<u8>> {
        let res = self
            .send("browsingContext.print", json!({"context": context}))
            .await?;
        decode_pdf(&res)
    }

    /// Ends the session (`session.end`); Firefox keeps running.
    pub async fn end(&self) -> Result<()> {
        self.send("session.end", json!({})).await.map(drop)
    }
}

fn decode_pdf(reply: &Value) -> Result<Vec<u8>> {
    let bytes = decode_data(reply, "browsingContext.print")?;
    if !bytes.starts_with(b"%PDF-") || !bytes.trim_ascii_end().ends_with(b"%%EOF") {
        return Err(Error::Command {
            method: "browsingContext.print".into(),
            error: "invalid response".into(),
            message: "missing PDF header or trailer".into(),
        });
    }
    Ok(bytes)
}

fn decode_data(reply: &Value, method: &str) -> Result<Vec<u8>> {
    let invalid = |reason: &str| Error::Command {
        method: method.into(),
        error: "invalid response".into(),
        message: reason.into(),
    };
    let data = reply["data"]
        .as_str()
        .ok_or_else(|| invalid("missing data"))?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .map_err(|_| invalid("invalid base64"))?;
    Ok(bytes)
}

fn decode_screenshot(reply: &Value) -> Result<Vec<u8>> {
    let bytes = decode_data(reply, "browsingContext.captureScreenshot")?;
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err(Error::Command {
            method: "browsingContext.captureScreenshot".into(),
            error: "invalid response".into(),
            message: "missing PNG signature".into(),
        });
    }
    Ok(bytes)
}

/// A BiDi `RemoteValue` as JSON, the way `JSON.stringify` sees it: primitives, arrays (and
/// sets), objects (and maps, keyed by their string form). What JSON lacks (NaN, Infinity,
/// undefined) becomes null; values JSON cannot hold (nodes, functions, promises) become their
/// type name.
pub fn remote_value_to_json(v: &Value) -> Value {
    let items = |v: &Value| v["value"].as_array().cloned().unwrap_or_default();
    match v["type"].as_str().unwrap_or_default() {
        "string" | "boolean" | "bigint" => v["value"].clone(),
        "number" => match &v["value"] {
            Value::Number(n) => Value::Number(n.clone()),
            Value::String(s) if s == "-0" => json!(0),
            _ => Value::Null,
        },
        "array" | "set" => Value::Array(items(v).iter().map(remote_value_to_json).collect()),
        "object" | "map" => Value::Object(
            items(v)
                .iter()
                .map(|pair| {
                    let key = match &pair[0] {
                        Value::String(s) => s.clone(),
                        other => remote_value_to_json(other).to_string(),
                    };
                    (key, remote_value_to_json(&pair[1]))
                })
                .collect::<Map<String, Value>>(),
        ),
        "undefined" | "null" | "" => Value::Null,
        other => Value::String(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[tokio::test]
    async fn group_cleanup_covers_failed_launch_drop_and_close() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("fake-firefox");
        for mode in ["bad", "drop", "close"] {
            let host = if mode == "bad" {
                "192.0.2.3"
            } else {
                "127.0.0.1"
            };
            std::fs::write(
                &exe,
                format!(
                    r#"#!/bin/sh
sleep 60 &
echo "$!" > "$0.pid"
echo "WebDriver BiDi listening on ws://{host}:1234" >&2
wait
"#
                ),
            )
            .unwrap();
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o700)).unwrap();
            let firefox = Firefox::launch(&exe, true).await;
            match mode {
                "bad" => assert!(matches!(firefox, Err(Error::Launch(_)))),
                "drop" => drop(firefox.unwrap()),
                _ => firefox.unwrap().try_close().await.unwrap(),
            }
            let pid = std::fs::read_to_string(exe.with_extension("pid")).unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(3);
            loop {
                let output = std::process::Command::new("ps")
                    .args(["-o", "stat=", "-p", pid.trim()])
                    .output()
                    .unwrap();
                let state = String::from_utf8_lossy(&output.stdout);
                if state.trim().is_empty() || state.trim().starts_with('Z') {
                    break;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "helper alive after {mode}"
                );
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        }
    }

    #[test]
    fn accepts_only_literal_loopback_bidi_listeners() {
        for url in ["ws://127.0.0.1:123", "ws://[::1]:456/"] {
            assert_eq!(loopback_endpoint(url).unwrap(), url.trim_end_matches('/'));
        }
        for url in [
            "ws://localhost:123",
            "ws://127.0.0.1:0",
            "ws://0.0.0.0:1",
            "ws://192.0.2.1:44",
            "ws://[::]:123",
            "ws://127.0.0.1:1@192.0.2.1:2",
            "ws://127.0.0.1:23/path",
            "http://127.0.0.1:23",
        ] {
            assert!(loopback_endpoint(url).is_err(), "{url}");
        }
    }

    #[test]
    fn initial_tab_distinguishes_startup_from_invalid_replies() {
        for tree in [
            json!({"contexts":[]}),
            json!({"contexts":[{"clientWindow":null,"context":null,"url":"about:blank"}]}),
        ] {
            assert_eq!(Session::initial_tab(&tree).unwrap(), None);
        }
        let ready = json!({"contexts":[{"context":"tab-id"}]});
        assert_eq!(Session::initial_tab(&ready).unwrap(), Some("tab-id"));
        for tree in [
            json!({}),
            json!({"contexts":[{}]}),
            json!({"contexts":[{"context":42}]}),
            json!({"contexts":[{"context":""}]}),
        ] {
            assert!(Session::initial_tab(&tree).is_err());
        }
    }

    #[test]
    fn inherited_writer_does_not_block_exit_or_runtime_drop() {
        use std::io::Write;
        let (reader, mut retained) = std::io::pipe().unwrap();
        let (done, finished) = std::sync::mpsc::channel();
        let task = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async {
                let mut child = Command::new(std::env::current_exe().unwrap())
                    .arg("--list")
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .kill_on_drop(true)
                    .spawn()
                    .unwrap();
                let result = endpoint(&mut child, stderr_lines(reader).unwrap()).await;
                assert!(matches!(result, Err(Error::Launch(msg)) if msg.contains("exited")));
            });
            drop(rt);
            done.send(()).unwrap();
        });
        finished
            .recv_timeout(Duration::from_secs(5))
            .expect("waited for stderr EOF");
        retained.write_all(&[b'x'; 128 * 1024]).unwrap();
        drop(retained);
        task.join().unwrap();
    }

    #[tokio::test]
    async fn stderr_noise_is_bounded_and_invalid_utf8_is_tolerated() {
        use std::io::Write;
        let (reader, mut writer) = std::io::pipe().unwrap();
        let mut lines = stderr_lines(reader).unwrap();
        let sender = std::thread::spawn(move || {
            writer.write_all(&[0xff; 9000]).unwrap();
            writeln!(writer, "\nWebDriver BiDi listening on ws://127.0.0.1:9222").unwrap();
        });
        assert_eq!(lines.recv().await.unwrap().chars().count(), 8192);
        assert_eq!(lines.recv().await.unwrap().chars().count(), 808);
        assert_eq!(
            lines.recv().await.as_deref(),
            Some("WebDriver BiDi listening on ws://127.0.0.1:9222")
        );
        sender.join().unwrap();
    }

    #[test]
    fn logs_are_bounded_and_unknown_events_are_ignored() {
        let mut logs = PageLogs::default();
        for i in 0..1002 {
            logs.record(&json!({"type":"console","method":"warn","text":i.to_string()}));
            logs.record(&json!({"type":"javascript","text":format!("TypeError: {i}")}));
        }
        logs.record(&json!({"type":"other"}));
        assert_eq!(logs.console.len(), 1000);
        assert_eq!(logs.errors.len(), 1000);
        assert_eq!(logs.console[0].kind, "warning");
        assert_eq!(logs.console[0].text, "2");
        assert_eq!(logs.errors[0].name, "TypeError");
        assert_eq!(logs.errors[0].message, "2");
    }

    #[tokio::test]
    async fn close_fails_waiting_commands_and_rejects_new_ones() {
        let pending = Pending::open();
        let (tx, rx) = oneshot::channel();
        let _command = pending.register(1, tx).unwrap();

        pending.close();
        pending.close();
        assert!(rx.await.is_err());

        let (tx, _) = oneshot::channel();
        assert!(matches!(pending.register(2, tx), Err(Error::Closed)));
    }

    #[tokio::test]
    async fn canceling_send_removes_its_waiter() {
        let (out, mut outgoing) = mpsc::unbounded_channel();
        let pending = Arc::new(Pending::open());
        let session = Arc::new(Session {
            logs: Default::default(),
            out,
            pending: pending.clone(),
            next_id: AtomicU64::new(1),
            tasks: [
                tokio::spawn(std::future::pending::<()>()),
                tokio::spawn(std::future::pending::<()>()),
            ],
        });
        let task = tokio::spawn(async move { session.send("test.command", json!({})).await });
        assert!(outgoing.recv().await.is_some());
        assert!(pending.0.lock().unwrap().as_ref().unwrap().contains_key(&1));

        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert!(!pending.0.lock().unwrap().as_ref().unwrap().contains_key(&1));
    }

    #[test]
    fn rejects_missing_or_malformed_screenshot_data() {
        for value in [
            json!({}),
            json!({"data": ""}),
            json!({"data": "!"}),
            json!({"data": "dGV4dA=="}),
        ] {
            assert!(matches!(
                decode_screenshot(&value),
                Err(Error::Command { .. })
            ));
        }
    }

    #[test]
    fn print_rejects_missing_corrupt_or_truncated_data() {
        for data in [
            json!(null),
            json!("!"),
            json!("JVBERi0="),
            json!("JSVFT0Y="),
        ] {
            let err = decode_pdf(&json!({"data":data})).unwrap_err();
            assert!(
                matches!(err, Error::Command { method, .. } if method == "browsingContext.print")
            );
        }
        let pdf = b"%PDF-1.7\n%%EOF\r\n";
        let reply = json!({"data":base64::engine::general_purpose::STANDARD.encode(pdf)});
        assert_eq!(decode_pdf(&reply).unwrap(), pdf);
    }

    #[test]
    fn remote_values_become_json() {
        // What Firefox 160 sent for `({ a: 1, b: [1, "two"], c: null })`.
        let object = json!({ "type": "object", "value": [
            ["a", { "type": "number", "value": 1 }],
            ["b", { "type": "array", "value": [
                { "type": "number", "value": 1 },
                { "type": "string", "value": "two" }
            ] }],
            ["c", { "type": "null" }]
        ] });
        assert_eq!(
            remote_value_to_json(&object),
            json!({ "a": 1, "b": [1, "two"], "c": null })
        );
        assert_eq!(
            remote_value_to_json(&json!({ "type": "string", "value": "Probe Page" })),
            json!("Probe Page")
        );
        assert_eq!(
            remote_value_to_json(&json!({ "type": "number", "value": "NaN" })),
            Value::Null
        );
        assert_eq!(
            remote_value_to_json(&json!({ "type": "undefined" })),
            Value::Null
        );
        assert_eq!(
            remote_value_to_json(&json!({ "type": "promise" })),
            json!("promise")
        );
    }
}

mod engine;
pub use engine::FirefoxEngine;
mod page;
pub use page::{FirefoxOptions, FirefoxPage};
