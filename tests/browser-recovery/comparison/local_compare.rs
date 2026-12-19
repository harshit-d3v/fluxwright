// Shared loopback benchmark harness. This is not a public package entry point.
use fluxwright::{BrowserEngine, Result};
use serde_json::json;
use std::time::{Duration, Instant};

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().collect();
    let port: u16 = args[1].parse().unwrap();
    let n: usize = args[2].parse().unwrap();
    let builder = BrowserEngine::builder()
        .chrome(std::env::var("FLUXWRIGHT_CHROMIUM").unwrap())
        .headless(true)
        .max_browsers(1)
        .max_contexts_per_browser(1)
        .navigation_timeout(Duration::from_secs(30))
        .action_timeout(Duration::from_secs(30));
    let builder = match args.get(3).map(String::as_str).unwrap_or("fluxwright") {
        "fluxwright" => builder,
        "fluxwright-windowless" => builder.args(["--no-startup-window"]),
        "fluxwright-low" => builder.low_memory(true),
        other => panic!("unknown memory profile {other}"),
    };
    let engine = builder.build().await?;
    let page = engine.acquire().await?;
    let mut rows = Vec::new();
    let mut start = Instant::now();
    for i in 0..(n + 10) {
        if i == 10 {
            println!("READY");
            start = Instant::now();
        }
        let t = Instant::now();
        let result: Result<bool> = async {
            page.goto(&format!("http://127.0.0.1:{port}/job/{i}"))
                .await?;
            let value = page
                .evaluate("document.querySelector('#result').textContent")
                .await?;
            Ok(value == json!(format!("ready-{i}")))
        }
        .await;
        let ms = t.elapsed().as_secs_f64() * 1000.;
        if i < 10 {
            assert!(result.unwrap(), "warm-up validation failed");
        } else {
            rows.push(json!([ms, matches!(result, Ok(true))]));
        }
    }
    println!(
        "{}",
        json!({"seconds":start.elapsed().as_secs_f64(),"rows":rows})
    );
    page.close().await?;
    engine.shutdown(Duration::from_secs(10)).await?;
    Ok(())
}
