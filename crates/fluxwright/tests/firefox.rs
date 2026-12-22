#![cfg(feature = "firefox")]
//! Drives a real Firefox over WebDriver BiDi. Needs Firefox: run with `--ignored`, with
//! FLUXWRIGHT_FIREFOX set to its path (default: `firefox` on PATH).

use std::path::PathBuf;

use fluxwright::firefox::{Error, Firefox, Session};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Serves `html` on a loopback port for every request, until the test ends.
async fn serve(html: &'static str) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf).await;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
                    html.len()
                );
                let _ = stream.write_all(resp.as_bytes()).await;
                let _ = stream.shutdown().await;
            });
        }
    });
    format!("http://{addr}/")
}

#[tokio::test]
#[ignore = "needs Firefox: run with --ignored (FLUXWRIGHT_FIREFOX sets its path)"]
async fn drives_firefox_over_bidi() {
    let exe =
        PathBuf::from(std::env::var("FLUXWRIGHT_FIREFOX").unwrap_or_else(|_| "firefox".into()));
    let url = serve("<!doctype html><title>BiDi Test</title><p id=p>hello</p>").await;

    let firefox = Firefox::launch(&exe, true).await.expect("launch Firefox");
    assert!(
        firefox.ws_url().starts_with("ws://127.0.0.1:"),
        "{}",
        firefox.ws_url()
    );
    let session = Session::connect(firefox.ws_url())
        .await
        .expect("BiDi session");
    let context = session.first_context().await.expect("browsing context");
    session.navigate(&context, &url).await.expect("navigate");

    assert_eq!(
        session.evaluate(&context, "document.title").await.unwrap(),
        json!("BiDi Test")
    );
    assert_eq!(
        session
            .evaluate(&context, "Promise.resolve(41 + 1)")
            .await
            .unwrap(),
        json!(42)
    );
    assert_eq!(
        session
            .evaluate(
                &context,
                "({ text: document.getElementById('p').textContent, n: [1, 2] })"
            )
            .await
            .unwrap(),
        json!({ "text": "hello", "n": [1, 2] })
    );
    match session
        .evaluate(&context, "(() => { throw new Error('boom') })()")
        .await
    {
        Err(Error::Evaluation(text)) => assert!(text.contains("boom"), "{text}"),
        other => panic!("expected Error::Evaluation, got {other:?}"),
    }
    match session.send("no.such.command", json!({})).await {
        Err(Error::Command { .. }) => {}
        other => panic!("expected Error::Command, got {other:?}"),
    }

    let png = session.screenshot(&context).await.expect("screenshot");
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");

    session.end().await.expect("session.end");
    drop(session);
    firefox.close().await;
}

#[cfg(feature = "page-backend")]
async fn page_contract<P: fluxwright::DocumentBackend>(
    page: &P,
    url: &str,
) -> Result<(), P::Error> {
    page.goto(url).await?;
    assert_eq!(
        page.evaluate(
            "Promise.resolve([document.title, document.querySelector('p').textContent, 42])"
        )
        .await?,
        json!(["Shared fixture", "loaded", 42])
    );
    assert!(page
        .evaluate("(() => { throw new Error('expected') })()")
        .await
        .is_err());
    let png = page.full_page_screenshot().await?;
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
    let pdf = page.default_pdf().await?;
    assert!(pdf.starts_with(b"%PDF-") && pdf.trim_ascii_end().ends_with(b"%%EOF"));
    // A failed evaluation and both exports must leave the page usable.
    assert!(page.screenshot().await?.starts_with(b"\x89PNG\r\n\x1a\n"));
    Ok(())
}

#[cfg(feature = "page-backend")]
#[tokio::test]
#[ignore = "needs stock Firefox and Chromium, both using a loopback fixture"]
async fn common_page_contract() {
    use fluxwright::firefox::FirefoxPage;
    use fluxwright::{BrowserEngine, JobOptions};
    use std::time::Duration;

    let url = serve("<!doctype html><title>Shared fixture</title><p>loaded</p>").await;
    let engine = BrowserEngine::builder()
        .max_browsers(1)
        .max_contexts_per_browser(1)
        .build()
        .await
        .unwrap();
    let result = engine
        .run(JobOptions::default().retries(0), |page| {
            let url = url.clone();
            async move { page_contract(&page, &url).await }
        })
        .await;
    engine.shutdown(Duration::from_secs(10)).await.unwrap();
    result.expect("Chromium contract");

    let exe =
        PathBuf::from(std::env::var_os("FLUXWRIGHT_FIREFOX").unwrap_or_else(|| "firefox".into()));
    let page = FirefoxPage::launch(&exe, true)
        .await
        .expect("Firefox launch");
    let result = page_contract(&page, &url).await;
    page.close().await.expect("end Firefox session");
    result.expect("Firefox contract");
}

#[cfg(feature = "page-backend")]
#[tokio::test]
#[ignore = "needs a native Firefox executable"]
async fn isolated_engine_jobs_use_fresh_profiles() {
    use fluxwright::firefox::{FirefoxOptions, FirefoxPage};
    use fluxwright::{BrowserEngine, IsolatedError, PageBackend};
    use std::time::Duration;

    let options = || {
        FirefoxOptions::new(
            std::env::var_os("FLUXWRIGHT_FIREFOX").unwrap_or_else(|| "firefox".into()),
            true,
        )
    };
    let url = serve("<!doctype html><title>Shared fixture</title><p>loaded</p>").await;
    let budget = Duration::from_secs(45);
    let first = BrowserEngine::run_isolated::<FirefoxPage, ()>(options(), budget, async |page| {
        page.goto(&url).await?;
        page.evaluate("localStorage.setItem('probe', 'first')")
            .await?;
        assert_eq!(
            page.evaluate("localStorage.getItem('probe')").await?,
            json!("first")
        );
        page.evaluate("(() => { throw new Error('job error') })()")
            .await?;
        Ok(())
    })
    .await;
    assert!(
        matches!(&first, Err(IsolatedError::Backend(Error::Evaluation(message))) if message.contains("job error")),
        "{first:?}"
    );
    BrowserEngine::run_isolated::<FirefoxPage, ()>(options(), budget, async |page| {
        page_contract(page, &url).await?;
        assert_eq!(
            page.evaluate("localStorage.getItem('probe')").await?,
            json!(null)
        );
        Ok(())
    })
    .await
    .unwrap();
}

#[tokio::test]
#[ignore = "needs a native Firefox executable"]
async fn native_input_survives_missing_element_and_invalid_key() {
    use fluxwright::firefox::{FirefoxOptions, FirefoxPage};
    use fluxwright::{BrowserEngine, PageBackend};
    let url = serve(
        r#"<!doctype html><meta charset="utf-8">
        <input id="name"><button id="send">Save</button>
        <script>
          window.keys = 0;
          document.querySelector('input').onkeydown = e => { if (e.isTrusted) keys++ };
          document.querySelector('button').onclick = e => {
            document.title = e.isTrusted ? document.querySelector('input').value : 'synthetic';
          };
        </script>"#,
    )
    .await;
    let options = FirefoxOptions::new(
        std::env::var_os("FLUXWRIGHT_FIREFOX").unwrap_or_else(|| "firefox".into()),
        true,
    );
    BrowserEngine::run_isolated::<FirefoxPage, ()>(
        options,
        std::time::Duration::from_secs(45),
        async |page| {
            page.goto(&url).await?;
            assert!(matches!(page.click("#absent").await, Err(Error::NoElement)));
            page.click("#name").await?;
            assert!(matches!(
                page.type_text("partial\u{e007}").await,
                Err(Error::UnsupportedKey)
            ));
            page.type_text("café-42").await?;
            page.click("#send").await?;
            assert_eq!(
                page.evaluate("[document.title,keys]").await?,
                json!(["café-42", 7])
            );
            Ok(())
        },
    )
    .await
    .unwrap();
}

#[tokio::test]
#[ignore = "needs native Firefox with WebDriver BiDi"]
async fn page_logs_are_routed_and_isolated() {
    use fluxwright::firefox::{FirefoxOptions, FirefoxPage};
    use fluxwright::{BrowserEngine, PageBackend};
    use std::time::Duration;
    let options = || {
        FirefoxOptions::new(
            std::env::var_os("FLUXWRIGHT_FIREFOX").unwrap_or_else(|| "firefox".into()),
            true,
        )
    };
    let url = serve("<!doctype html><title>logs</title><script>console.warn('before-load'); setTimeout(()=>{throw new TypeError('async-failure')}, 10)</script>").await;
    BrowserEngine::run_isolated::<FirefoxPage, ()>(
        options(),
        Duration::from_secs(45),
        async |page| {
            page.goto(&url).await?;
            assert_eq!(page.evaluate("console.log('after-load'); 42").await?, 42);
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let messages = page.console_messages();
                    if messages
                        .iter()
                        .any(|m| m.kind == "warning" && m.text.contains("before-load"))
                        && messages
                            .iter()
                            .any(|m| m.kind == "log" && m.text.contains("after-load"))
                        && page
                            .page_errors()
                            .iter()
                            .any(|e| e.message.contains("async-failure"))
                    {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap_or_else(|_| {
                panic!(
                    "messages {:?} errors {:?}",
                    page.console_messages(),
                    page.page_errors()
                )
            });
            assert_eq!(page.evaluate("document.title").await?, "logs");
            Ok(())
        },
    )
    .await
    .unwrap();
    BrowserEngine::run_isolated::<FirefoxPage, ()>(
        options(),
        Duration::from_secs(45),
        async |page| {
            assert!(!page
                .console_messages()
                .iter()
                .any(|m| m.text.contains("before-load")));
            assert!(!page
                .page_errors()
                .iter()
                .any(|e| e.message.contains("async-failure")));
            Ok(())
        },
    )
    .await
    .unwrap();
}

#[tokio::test]
#[ignore = "needs a native Firefox executable"]
async fn document_capture_and_print_preserve_page_state() {
    use fluxwright::firefox::{FirefoxOptions, FirefoxPage};
    use fluxwright::{BrowserEngine, PageBackend};
    let options = FirefoxOptions::new(
        std::env::var_os("FLUXWRIGHT_FIREFOX").unwrap_or_else(|| "firefox".into()),
        true,
    );
    let url = serve("<!doctype html><title>Print probe</title><main style='height:300vh'>First page</main><p>Last page</p>").await;
    BrowserEngine::run_isolated::<FirefoxPage, ()>(
        options,
        std::time::Duration::from_secs(60),
        async |page| {
            page.goto(&url).await?;
            let height = |png: &[u8]| u32::from_be_bytes(png[20..24].try_into().unwrap());
            let viewport = page.screenshot().await?;
            let full = page.full_page_screenshot().await?;
            assert!(height(&viewport) > 0);
            assert!(height(&full) >= 3 * height(&viewport));
            let pdf = page.pdf().await?;
            assert!(pdf.starts_with(b"%PDF-") && pdf.len() > 1024);
            assert!(pdf.trim_ascii_end().ends_with(b"%%EOF"));
            assert_eq!(page.evaluate("document.title").await?, "Print probe");
            assert_eq!(page.evaluate("window.scrollY").await?, 0);
            Ok(())
        },
    )
    .await
    .unwrap();
}

fn pool() -> fluxwright::firefox::FirefoxEngine {
    use fluxwright::firefox::{FirefoxEngine, FirefoxOptions};
    FirefoxEngine::new(
        FirefoxOptions::new(std::env::var_os("FLUXWRIGHT_FIREFOX").unwrap(), true),
        1,
        1,
    )
    .unwrap()
}

#[tokio::test]
#[ignore = "requires native Firefox"]
async fn pooled_jobs_reuse_process_without_sharing_site_data() {
    use fluxwright::PageBackend;
    use std::time::Duration;
    let engine = pool();
    let url = serve("<!doctype html><title>Context</title><input id=test>").await;
    for i in 0..3 {
        let result = engine.run(Duration::from_secs(45), async |page| {
            page.goto(&url).await?;
            assert_eq!(page.evaluate("[document.cookie, localStorage.getItem('marker')]").await?, json!(["",null]));
            assert!(!page.console_messages().iter().any(|m| m.text == "previous-job"));
            page.evaluate("document.cookie='job=1';localStorage.setItem('marker','1');console.warn('previous-job');1").await?;
            assert_eq!(page.evaluate("[document.cookie, localStorage.getItem('marker')]").await?, json!(["job=1","1"]));
            page.click("#test").await?;
            page.type_text(&format!("value-{i}")).await?;
            page.evaluate("document.querySelector('#test').value").await
        }).await.unwrap();
        assert_eq!(result, json!(format!("value-{i}")));
        assert_eq!(engine.launches(), 1);
    }
    engine.shutdown(Duration::from_secs(5)).await.unwrap();
    assert!(matches!(
        engine.run(Duration::from_secs(1), async |_| Ok(())).await,
        Err(Error::ShuttingDown)
    ));
}

#[tokio::test]
#[ignore = "requires native Firefox"]
async fn cancelled_and_failed_jobs_discard_worker() {
    use fluxwright::PageBackend;
    use std::time::Duration;
    let engine = pool();
    let budget = Duration::from_secs(45);
    let (started, ready) = tokio::sync::oneshot::channel();
    {
        let running = engine.run::<()>(budget, async |page| {
            assert_eq!(page.evaluate("40+2").await?, json!(42));
            started.send(()).unwrap();
            std::future::pending().await
        });
        tokio::select! {
            result = running => panic!("job exited early: {result:?}"),
            result = ready => result.unwrap(),
        }
    }
    let failed = engine
        .run::<()>(budget, async |_| Err(Error::NoElement))
        .await;
    assert!(matches!(failed, Err(Error::NoElement)), "{failed:?}");
    assert_eq!(
        engine
            .run(budget, async |page| page.evaluate("7*6").await)
            .await
            .unwrap(),
        json!(42)
    );
    assert_eq!(engine.launches(), 3);
    engine.shutdown(Duration::from_secs(5)).await.unwrap();
}

#[tokio::test]
#[ignore = "requires native Firefox"]
async fn pooled_page_waits_resize_and_timeout_recovery() {
    use fluxwright::PageBackend;
    use std::time::Duration;
    let engine = pool();
    let url = serve("<!doctype html><title>Ready</title><script>setTimeout(()=>document.body.innerHTML='<p id=ready>ok</p>',200)</script>").await;
    let budget = Duration::from_secs(45);
    engine
        .run(budget, async |page| {
            page.goto(&url).await?;
            assert_eq!(page.title().await?, "Ready");
            assert_eq!(page.url().await?, url);
            page.set_viewport_size(830, 620).await?;
            assert_eq!(
                page.evaluate("[innerWidth,innerHeight]").await?,
                json!([830, 620])
            );
            page.reload().await?;
            page.wait_for_selector("#ready", Duration::from_secs(5))
                .await?;
            assert!(matches!(
                page.wait_for_selector("#missing", Duration::from_millis(150))
                    .await,
                Err(Error::Timeout(_))
            ));
            assert!(matches!(
                page.wait_for_selector("[", Duration::from_secs(5)).await,
                Err(Error::Command { .. })
            ));
            Ok(())
        })
        .await
        .unwrap();
    let mut active = false;
    let timed = engine
        .run(Duration::from_secs(5), async |page| {
            active = true;
            page.evaluate("new Promise(() => {})").await
        })
        .await;
    assert!(active && matches!(timed, Err(Error::Timeout(_))));
    engine
        .run(budget, async |page| {
            assert_eq!(page.evaluate("7*6").await?, json!(42));
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(engine.launches(), 2);

    // Advance only the callback's clock, keeping real browser setup and teardown live.
    let mut completed = false;
    let late = engine
        .run(budget, async |_| {
            tokio::time::pause();
            tokio::time::advance(budget).await;
            tokio::time::resume();
            completed = true;
            Ok(())
        })
        .await;
    assert!(completed && matches!(late, Err(Error::Timeout(_))));
    engine
        .run(budget, async |page| {
            assert_eq!(page.evaluate("6*7").await?, json!(42));
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(engine.launches(), 3);
    engine.shutdown(Duration::from_secs(5)).await.unwrap();
}

#[tokio::test]
#[ignore = "requires native Firefox"]
async fn concurrent_workers_drain_during_shutdown() {
    use fluxwright::firefox::{FirefoxEngine, FirefoxOptions};
    use fluxwright::PageBackend;
    use std::time::Duration;
    let engine = FirefoxEngine::new(
        FirefoxOptions::new(std::env::var_os("FLUXWRIGHT_FIREFOX").unwrap(), true),
        2,
        0,
    )
    .unwrap();
    let budget = Duration::from_secs(60);
    let entered = tokio::sync::Barrier::new(3);
    let release = tokio::sync::Barrier::new(3);
    let submit = || {
        engine.run(budget, async |page| {
            entered.wait().await;
            release.wait().await;
            page.evaluate("42").await
        })
    };
    let control = async {
        entered.wait().await;
        assert_eq!(engine.launches(), 2);
        assert!(matches!(submit().await, Err(Error::QueueFull)));
        let mut drain = Box::pin(engine.shutdown(Duration::from_secs(15)));
        assert!(futures_util::poll!(&mut drain).is_pending());
        assert!(matches!(submit().await, Err(Error::ShuttingDown)));
        release.wait().await;
        drain.await
    };
    let (one, two, ()) = tokio::time::timeout(budget, async {
        tokio::try_join!(submit(), submit(), control)
    })
    .await
    .unwrap()
    .unwrap();
    assert_eq!((one, two), (json!(42), json!(42)));
}
