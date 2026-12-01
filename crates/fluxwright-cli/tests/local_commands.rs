//! The local CLI commands, run as a user would: `doctor`, the `start` daemon answering `stats`
//! and `browsers` over its socket (a named pipe on Windows), `install` and `show-trace`.
//! `benchmark` shells out to `cargo run` and is left to the bench workflow.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

fn fluxwright(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_fluxwright"))
        .args(args)
        .output()
        .expect("run fluxwright")
}

fn stdout_json(out: &Output) -> Value {
    assert!(
        out.status.success(),
        "fluxwright failed ({}): {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "stdout is not JSON ({e}): {}",
            String::from_utf8_lossy(&out.stdout)
        )
    })
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fluxwright-cli-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

struct KillOnDrop(Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn doctor_reports_this_machine() {
    let report = stdout_json(&fluxwright(&["doctor"]));
    assert_eq!(report["os"], std::env::consts::OS, "{report}");
    assert_eq!(report["arch"], std::env::consts::ARCH, "{report}");
    assert_eq!(
        report["chrome_ok"], true,
        "the test machine has Chrome: {report}"
    );
    assert!(report["chrome"].is_string(), "{report}");
}

/// The daemon builds its engine before it listens, so the first calls retry until it answers.
#[test]
fn start_daemon_answers_stats_and_browsers() {
    #[cfg(windows)]
    let sock = format!(r"\\.\pipe\fluxwright-test-{}", std::process::id());
    #[cfg(unix)]
    let sock = std::env::temp_dir()
        .join(format!("fw-test-{}.sock", std::process::id()))
        .to_string_lossy()
        .into_owned();

    let _daemon = KillOnDrop(
        Command::new(env!("CARGO_BIN_EXE_fluxwright"))
            .args([
                "--socket",
                sock.as_str(),
                "start",
                "--max-browsers",
                "1",
                "--max-contexts",
                "1",
            ])
            .stdin(Stdio::null())
            .spawn()
            .expect("spawn fluxwright start"),
    );

    let deadline = Instant::now() + Duration::from_secs(60);
    let stats = loop {
        let out = fluxwright(&["--socket", sock.as_str(), "stats"]);
        if out.status.success() {
            break out;
        }
        assert!(
            Instant::now() < deadline,
            "daemon never answered stats: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        std::thread::sleep(Duration::from_millis(250));
    };
    let reply = stdout_json(&stats);
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(reply["body"].is_object(), "{reply}");

    let reply = stdout_json(&fluxwright(&["--socket", sock.as_str(), "browsers"]));
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(reply["body"].is_array(), "{reply}");

    #[cfg(unix)]
    let _ = std::fs::remove_file(&sock);
}

/// Resolves this platform's Chrome for Testing download from the live manifest, without
/// downloading it.
#[test]
fn install_dry_run_resolves_a_download_for_this_platform() {
    let dir = temp_dir("install-dry");
    let rec = stdout_json(&fluxwright(&[
        "install",
        "--dry-run",
        "--path",
        dir.to_str().unwrap(),
    ]));
    assert_eq!(rec["browser"], "chrome-headless-shell", "{rec}");
    assert_eq!(rec["dry_run"], true, "{rec}");
    let platform = rec["platform"].as_str().expect("platform");
    let url = rec["url"].as_str().expect("url");
    assert!(
        url.starts_with("https://") && url.contains(platform),
        "{rec}"
    );
    let exe = rec["executable"].as_str().expect("executable");
    assert!(Path::new(exe).starts_with(&dir), "{rec}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A real download on one OS only (the archive is about 100 MB): the installed headless shell
/// must render a page, and a second install must find it in place.
#[cfg(target_os = "linux")]
#[test]
fn install_downloads_a_working_headless_shell() {
    let dir = temp_dir("install");
    let path = dir.to_str().unwrap();
    let rec = stdout_json(&fluxwright(&["install", "--path", path]));
    assert_eq!(rec["already_installed"], false, "{rec}");
    let exe = rec["executable"].as_str().expect("executable").to_string();

    let out = Command::new(&exe)
        .args([
            "--headless",
            "--no-sandbox",
            "--disable-gpu",
            "--dump-dom",
            "data:text/html,<title>installed</title>",
        ])
        .output()
        .expect("run the installed headless shell");
    let dom = String::from_utf8_lossy(&out.stdout);
    assert!(
        dom.contains("<title>installed</title>"),
        "headless shell did not render ({}): {dom}\n{}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );

    let again = stdout_json(&fluxwright(&["install", "--path", path]));
    assert_eq!(again["already_installed"], true, "{again}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// `show-trace -o` writes a report for a real trace; without `-o` it serves the viewer.
#[tokio::test(flavor = "multi_thread")]
async fn show_trace_exports_html_and_serves_the_viewer() {
    let dir = temp_dir("trace");
    let zip = dir.join("trace.zip");

    let eng = fluxwright::BrowserEngine::builder()
        .max_browsers(1)
        .build()
        .await
        .expect("engine");
    let ctx = eng.acquire_context().await.expect("context");
    ctx.tracing()
        .start(fluxwright::TracingStartOptions {
            screenshots: true,
            snapshots: true,
            ..Default::default()
        })
        .await
        .expect("start tracing");
    let page = ctx.new_page().await.expect("page");
    page.goto("data:text/html,<title>Trace CLI</title><button id=b onclick=\"this.textContent='done'\">go</button>")
        .await
        .expect("goto");
    page.locator("#b").click().await.expect("click");
    ctx.tracing().stop(Some(&zip)).await.expect("stop tracing");
    drop(page);
    drop(ctx);
    eng.shutdown(Duration::from_secs(5))
        .await
        .expect("shutdown");

    let report = dir.join("report.html");
    let out = fluxwright(&[
        "show-trace",
        zip.to_str().unwrap(),
        "-o",
        report.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let msg = String::from_utf8_lossy(&out.stdout);
    assert!(msg.contains("Wrote trace viewer HTML"), "{msg}");
    let html = std::fs::read_to_string(&report).expect("report written");
    assert!(
        html.to_ascii_lowercase().contains("<html"),
        "not HTML: {}",
        &html[..html.len().min(200)]
    );

    // The viewer prints its address first, then serves until it is stopped.
    let mut viewer = KillOnDrop(
        Command::new(env!("CARGO_BIN_EXE_fluxwright"))
            .args([
                "show-trace",
                zip.to_str().unwrap(),
                "--listen",
                "127.0.0.1:0",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .expect("spawn the trace viewer"),
    );
    // Kept open until the requests are done, so the viewer never writes to a closed pipe.
    let mut stdout = BufReader::new(viewer.0.stdout.take().expect("viewer stdout"));
    let mut line = String::new();
    stdout.read_line(&mut line).expect("viewer address line");
    let addr = line
        .split("http://")
        .nth(1)
        .and_then(|rest| rest.split('/').next())
        .unwrap_or_else(|| panic!("no address in {line:?}"))
        .to_string();
    for (path, expect) in [("/healthz", "ok"), ("/", "<html")] {
        let mut stream = std::net::TcpStream::connect(&addr).expect("connect to the viewer");
        stream
            .write_all(
                format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n")
                    .as_bytes(),
            )
            .expect("write request");
        let mut resp = String::new();
        stream.read_to_string(&mut resp).expect("read response");
        assert!(
            resp.starts_with("HTTP/1.1 200") && resp.to_ascii_lowercase().contains(expect),
            "GET {path}: {}",
            &resp[..resp.len().min(300)]
        );
    }
    drop(viewer);
    drop(stdout);
    let _ = std::fs::remove_dir_all(&dir);
}
