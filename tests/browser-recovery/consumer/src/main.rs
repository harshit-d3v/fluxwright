use fluxwright::firefox::{FirefoxOptions, FirefoxPage};
use fluxwright::{BrowserEngine, PageBackend};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}/", listener.local_addr()?);
    let fixture = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut request = [0; 4096];
                let _ = stream.read(&mut request).await;
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close\r\n\r\n<!doctype html><title>Consumer</title><input id=name><button onclick='document.title=document.querySelector(\"input\").value'>Save</button>").await;
                let _ = stream.shutdown().await;
            });
        }
    });
    let options = || FirefoxOptions {
        executable: std::env::var_os("FLUXWRIGHT_FIREFOX")
            .expect("Firefox path")
            .into(),
        headless: true,
    };
    // Cancel a real job while its process and session are live.
    let (started, ready) = tokio::sync::oneshot::channel();
    {
        let pending = BrowserEngine::run_isolated::<FirefoxPage, ()>(
            options(),
            Duration::from_secs(45),
            async |page| {
                page.goto(&url).await?;
                assert_eq!(page.evaluate("document.title").await?, "Consumer");
                started.send(()).unwrap();
                std::future::pending().await
            },
        );
        tokio::select! {
            result = pending => panic!("job ended before cancellation: {result:?}"),
            result = ready => result.unwrap(),
        }
    }
    println!("Cancelled an active Firefox job after DOM verification");
    if std::env::var_os("CHECK_LIVE_TIMEOUT").is_some() {
        let mut active = false;
        let result = BrowserEngine::run_isolated::<FirefoxPage, ()>(
            options(),
            Duration::from_secs(15),
            async |page| {
                page.goto(&url).await?;
                assert_eq!(page.evaluate("document.title").await?, "Consumer");
                active = true;
                page.evaluate("new Promise(() => {})").await?;
                Ok(())
            },
        )
        .await;
        assert!(active, "deadline expired before the pending command");
        assert!(
            matches!(result, Err(fluxwright::IsolatedError::Timeout)),
            "{result:?}"
        );
        println!("Deadline interrupted a pending BiDi evaluation");
    }
    let (title, png) = BrowserEngine::run_isolated::<FirefoxPage, _>(
        options(),
        Duration::from_secs(45),
        async |page| {
            page.goto(&url).await?;
            let title = page.evaluate("Promise.resolve(document.title)").await?;
            assert!(!page.console_messages().iter().any(|m| m.text.contains("client-log")));
            page.evaluate("console.warn('client-log'); setTimeout(() => { throw new Error('client-fault') }, 10); 1").await?;
            tokio::time::timeout(Duration::from_secs(5), async {
                while !page.console_messages().iter().any(|m| m.kind=="warning" && m.text.contains("client-log"))
                    || !page.page_errors().iter().any(|e| e.message.contains("client-fault")) {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }).await.expect("missing Firefox log events");
            println!("Public Firefox console and uncaught error snapshots passed");
            page.click("#name").await?;
            page.type_text("public-42").await?;
            page.click("button").await?;
            assert_eq!(page.evaluate("document.title").await?, "public-42");
            println!("Public native pointer and keyboard round trip passed");
            let png = page.screenshot().await?;
            let full = page.full_page_screenshot().await?;
            assert!(full.starts_with(b"\x89PNG\r\n\x1a\n"));
            let pdf = page.pdf().await?;
            assert!(pdf.starts_with(b"%PDF-") && pdf.trim_ascii_end().ends_with(b"%%EOF"));
            println!("Public full-page PNG ({} bytes) and PDF ({} bytes) passed", full.len(), pdf.len());
            Ok((title, png))
        },
    )
    .await?;
    let pool = fluxwright::firefox::FirefoxEngine::new(options(), 1, 1)?;
    for _ in 0..2 {
        pool.run(Duration::from_secs(45), async |page| {
            page.goto(&url).await?;
            assert_eq!(page.evaluate("document.cookie").await?, "");
            page.evaluate("document.cookie='local=1'").await?;
            Ok(())
        }).await?;
    }
    assert_eq!(pool.launches(), 1);
    pool.shutdown(Duration::from_secs(5)).await?;
    println!("Public pooled Firefox context isolation passed");
    fixture.abort();
    assert_eq!(title, "Consumer");
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
    println!(
        "Public consumer verified awaited DOM result and PNG ({} bytes)",
        png.len()
    );
    Ok(())
}
