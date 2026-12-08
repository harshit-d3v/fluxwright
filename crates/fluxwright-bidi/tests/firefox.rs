//! Drives a real Firefox over WebDriver BiDi. Needs Firefox: run with `--ignored`, with
//! FLUXWRIGHT_FIREFOX set to its path (default: `firefox` on PATH). CI does this on Linux.

use std::path::PathBuf;

use fluxwright_bidi::{Error, Firefox, Session};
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
