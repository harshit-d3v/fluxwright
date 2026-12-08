use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use fluxwright::{BrowserEngine, ColorScheme, JobOptions, Proxy, QueueFullMode, StorageState, WaitUntil};
use serde_json::json;

fn kill_pid(pid: u32) {
    if cfg!(windows) {
        let _ = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .status();
    } else {
        let _ = Command::new("kill")
            .args(["-9", &pid.to_string()])
            .status();
    }
}

async fn engine(max_browsers: usize, max_ctx: usize) -> BrowserEngine {
    BrowserEngine::builder()
        .max_browsers(max_browsers)
        .max_contexts_per_browser(max_ctx)
        .memory_ceiling_mb(16_384)
        .queue_capacity(64)
        .acquire_timeout(Duration::from_secs(60))
        .build()
        .await
        .expect("engine")
}

/// Playwright's newContext options: the page and its HTTP requests both see them, and the next
/// job on the same browser gets Chrome's defaults back.
#[tokio::test(flavor = "multi_thread")]
async fn emulation_and_permissions() {
    let srv = benchmark_server::spawn("127.0.0.1:0").await.unwrap();
    let eng = engine(1, 2).await;
    let opts = JobOptions::default()
        .user_agent("FluxTest/1.0")
        .locale("de-DE")
        .timezone("Asia/Tokyo")
        .geolocation(35.68, 139.69)
        .permissions(["geolocation"])
        .viewport(500, 400)
        .device_scale_factor(2.0)
        .color_scheme(ColorScheme::Dark);
    let page = eng.acquire_job(&opts).await.unwrap();
    page.goto(&format!("{}/headers", srv.base_url)).await.unwrap();
    let sent = page.evaluate("document.body.innerText").await.unwrap();
    let sent = sent.as_str().unwrap();
    assert!(sent.starts_with("FluxTest/1.0\nde-DE"), "request headers: {sent:?}");
    let seen = page
        .evaluate(
            r#"(async () => {
                const pos = await new Promise((ok, err) => navigator.geolocation.getCurrentPosition(ok, err));
                return [navigator.userAgent, navigator.language, Intl.DateTimeFormat().resolvedOptions().timeZone,
                    pos.coords.latitude, pos.coords.longitude, innerWidth, innerHeight, devicePixelRatio,
                    matchMedia('(prefers-color-scheme: dark)').matches].join('|');
            })()"#,
        )
        .await
        .unwrap();
    assert_eq!(seen, json!("FluxTest/1.0|de-DE|Asia/Tokyo|35.68|139.69|500|400|2|true"));
    // A popup is a new page in the same context, with a session of its own.
    let popup = page
        .evaluate(
            r#"(async () => {
                const w = window.open(location.href);
                // Not the initial about:blank, which is already "complete" and exists before the
                // popup's session does.
                const loaded = () => w.location.href === location.href && w.document.readyState === 'complete';
                for (let i = 0; i < 250 && !loaded(); i++) await new Promise(r => setTimeout(r, 20));
                return [w.navigator.userAgent, w.innerWidth, w.Intl.DateTimeFormat().resolvedOptions().timeZone].join('|');
            })()"#,
        )
        .await
        .unwrap();
    assert_eq!(popup, json!("FluxTest/1.0|500|Asia/Tokyo"));
    drop(page);

    let plain = eng.acquire().await.unwrap();
    plain.goto(&format!("{}/headers", srv.base_url)).await.unwrap();
    assert_ne!(plain.evaluate("navigator.userAgent").await.unwrap(), json!("FluxTest/1.0"));
    let unknown = eng.acquire_job(&JobOptions::default().permissions(["teleport"])).await;
    assert!(unknown.is_err(), "an unknown permission must fail the job, not be ignored");
}

/// An iframe from another site runs in its own process and DevTools session, which gets the
/// same emulation when it attaches.
#[tokio::test(flavor = "multi_thread")]
async fn emulation_reaches_cross_site_iframes() {
    use axum::{response::Html, routing::get, Router};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let top = format!(r#"<!doctype html><iframe src="http://localhost:{port}/who"></iframe>"#);
    let who = r#"<!doctype html><script>document.write('<p id=who>' + [navigator.userAgent, navigator.language,
        Intl.DateTimeFormat().resolvedOptions().timeZone, matchMedia('(prefers-color-scheme: dark)').matches]
        .join('|') + '</p>')</script>"#;
    let app = Router::new()
        .route("/", get(move || async move { Html(top) }))
        .route("/who", get(move || async move { Html(who) }));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let eng = engine(1, 1).await;
    let opts = JobOptions::default()
        .user_agent("FluxTest/1.0")
        .locale("de-DE")
        .timezone("Asia/Tokyo")
        .color_scheme(ColorScheme::Dark);
    let page = eng.acquire_job(&opts).await.unwrap();
    page.goto(&format!("http://127.0.0.1:{port}/")).await.unwrap();
    let seen = page.frame_locator("iframe").locator("#who").text_content().await.unwrap();
    assert_eq!(seen.as_deref(), Some("FluxTest/1.0|de-DE|Asia/Tokyo|true"));
}

/// getByLabel, getByPlaceholder, getByTestId, and narrowing with nth, filter and chained locators.
#[tokio::test(flavor = "multi_thread")]
async fn more_locators_and_chaining() {
    let eng = engine(1, 1).await;
    let page = eng.acquire().await.unwrap();
    page.goto(concat!(
        "data:text/html,<title>t</title>",
        "<label for=e>Email address</label><input id=e>",
        "<label>Password <input type=password id=p></label>",
        "<span id=lbl>Search terms</span><input id=s aria-labelledby=lbl>",
        "<input id=n aria-label=Nickname><input id=c placeholder='Your city'>",
        "<button data-testid=save-btn>Save</button>",
        "<ul><li>Apple <button onclick=\"document.title='Apple'\">Buy</button></li>",
        "<li>Banana <button onclick=\"document.title='Banana'\">Buy</button></li>",
        "<li>Cherry <button onclick=\"document.title='Cherry'\">Buy</button></li></ul>",
        "<p>a &gt;&gt; b</p>",
        "<form id=draft><input type=submit value='Save draft'></form><form id=pub><input type=submit value=Publish></form>",
    ))
    .await
    .unwrap();

    page.get_by_label("email ADDRESS", false).fill("e").await.unwrap();
    page.get_by_label("Password", true).fill("p").await.unwrap();
    page.get_by_label("search terms", false).fill("s").await.unwrap();
    page.get_by_label("Nickname", true).fill("n").await.unwrap();
    page.get_by_placeholder("city", false).fill("c").await.unwrap();
    let values = page.evaluate("['e','p','s','n','c'].map(id => document.getElementById(id).value).join('')").await.unwrap();
    assert_eq!(values, json!("epsnc"));
    assert_eq!(page.get_by_test_id("save-btn").text_content().await.unwrap().as_deref(), Some("Save"));

    let items = page.locator("li");
    let first_word = |t: Option<String>| t.unwrap().split_whitespace().next().unwrap().to_string();
    assert_eq!(first_word(items.first().text_content().await.unwrap()), "Apple");
    assert_eq!(first_word(items.nth(1).text_content().await.unwrap()), "Banana");
    assert_eq!(first_word(items.nth(-2).text_content().await.unwrap()), "Banana");
    assert_eq!(first_word(items.last().text_content().await.unwrap()), "Cherry");
    page.get_by_role("listitem", None, false)
        .filter_has_text("cherry")
        .get_by_role("button", Some("Buy"), true)
        .click()
        .await
        .unwrap();
    assert_eq!(page.title().await.unwrap(), "Cherry");
    // Quoted, so the >> in the text does not split the selector.
    assert_eq!(page.get_by_text("a >> b", true).text_content().await.unwrap().as_deref(), Some("a >> b"));
    // A button's text is its value, for filter as for getByText.
    let form = page.locator("form").filter_has_text("publish").evaluate("el => el.id", None).await.unwrap();
    assert_eq!(form, json!("pub"));
    let err = page.locator("li >> nth=x").text_content().await.unwrap_err().to_string();
    assert!(err.contains("nth= expects an integer"), "{err}");
}

/// The page decodes each PNG itself: exact size, and the element's own colour at its edges,
/// so an offset of even a pixel or two shows.
#[tokio::test(flavor = "multi_thread")]
async fn element_screenshots() {
    use base64::Engine;

    let eng = engine(1, 1).await;
    let page = eng.acquire_job(&JobOptions::default().viewport(800, 600)).await.unwrap();
    page.goto(concat!(
        "data:text/html,<body style='margin:0;background:%2300f'>",
        "<div style='height:1500px'></div>",
        "<div id=red style='width:50px;height:30px;margin-left:70px;background:%23f00'></div>",
        "<div id=tall style='width:20px;height:1000px;margin-left:5px;background:%230f0'></div>",
        "<div style='height:1500px'></div>",
        "<iframe style='width:300px;height:200px;border:0;margin-left:33px' srcdoc=\"<body style='margin:0;background:%23000'>",
        "<div style='height:900px'></div><div id=yellow style='width:40px;height:20px;margin-left:9px;background:%23ff0'></div>\"></iframe>",
    ))
    .await
    .unwrap();

    let check = |png: Vec<u8>| {
        let b64 = base64::engine::general_purpose::STANDARD.encode(png);
        format!(
            r#"(async () => {{
                const img = new Image(); img.src = 'data:image/png;base64,{b64}'; await img.decode();
                const c = document.createElement('canvas'); c.width = img.width; c.height = img.height;
                const g = c.getContext('2d'); g.drawImage(img, 0, 0);
                const px = (x, y) => [...g.getImageData(x, y, 1, 1).data.slice(0, 3)].join(' ');
                return [img.width, img.height, px(0, 0), px(img.width - 1, img.height - 1)].join('|');
            }})()"#
        )
    };
    let red = page.locator("#red").screenshot().await.unwrap();
    assert_eq!(page.evaluate(&check(red)).await.unwrap(), json!("50|30|255 0 0|255 0 0"));
    let tall = page.locator("#tall").screenshot().await.unwrap();
    assert_eq!(page.evaluate(&check(tall)).await.unwrap(), json!("20|1000|0 255 0|0 255 0"));
    let yellow = page.frame_locator("iframe").locator("#yellow").screenshot().await.unwrap();
    assert_eq!(page.evaluate(&check(yellow)).await.unwrap(), json!("40|20|255 255 0|255 255 0"));
}

/// Touch, no scripts and no network, as Playwright's hasTouch, javaScriptEnabled and offline.
#[tokio::test(flavor = "multi_thread")]
async fn touch_scripts_off_and_offline() {
    let eng = engine(1, 2).await;
    let mut opts = JobOptions::default().viewport(390, 800);
    opts.emulation.is_mobile = true;
    opts.emulation.has_touch = true;
    opts.emulation.offline = true;
    let page = eng.acquire_job(&opts).await.unwrap();
    page.goto("data:text/html,<meta name=viewport content='width=device-width'><title>t</title>").await.unwrap();
    let seen = page
        .evaluate("[navigator.maxTouchPoints > 0, 'ontouchstart' in window, navigator.onLine, innerWidth].join('|')")
        .await
        .unwrap();
    assert_eq!(seen, json!("true|true|false|390"));
    drop(page);

    let mut opts = JobOptions::default();
    opts.emulation.javascript_enabled = Some(false);
    let page = eng.acquire_job(&opts).await.unwrap();
    page.goto("data:text/html,<title>static</title><script>document.title = 'ran'</script>").await.unwrap();
    assert_eq!(page.title().await.unwrap(), "static");
    drop(page);
    eng.shutdown(Duration::from_secs(5)).await.unwrap();
}

/// PDFs and the screenshot formats: real PDF, JPEG and WebP bytes, a clip relative to the
/// viewport, a transparent background that resets, locator options and headed PDF rejection.
#[tokio::test(flavor = "multi_thread")]
async fn pdf_and_screenshot_formats() {
    use base64::Engine;
    use fluxwright::{Clip, ImageFormat, PdfMargin, PdfOptions, ScreenshotOptions};

    let eng = engine(1, 1).await;
    let page = eng.acquire_job(&JobOptions::default().viewport(400, 300)).await.unwrap();
    page.goto(concat!(
        "data:text/html,<body style='margin:0'><div style='height:2000px'></div>",
        "<div id=box style='width:40px;height:20px;margin-left:10px;background:%23f00'></div><h1>Report</h1><div style='height:2000px'></div>",
    ))
    .await
    .unwrap();

    let pdf = page
        .pdf(&PdfOptions {
            format: Some("A4".into()),
            landscape: true,
            print_background: true,
            scale: Some(0.9),
            page_ranges: Some("1".into()),
            margin: PdfMargin {
                top: Some("10mm".into()),
                right: Some("10mm".into()),
                bottom: Some("10mm".into()),
                left: Some("10mm".into()),
            },
            display_header_footer: true,
            header_template: Some("<span class=title></span>".into()),
            footer_template: Some("<span class=pageNumber></span>".into()),
            outline: true,
            tagged: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(pdf.starts_with(b"%PDF-"), "not a PDF: {:?}", &pdf[..pdf.len().min(8)]);
    let err = page
        .pdf(&PdfOptions { format: Some("A9".into()), ..Default::default() })
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("unknown format"), "{err}");

    let png = page.screenshot().await.unwrap();
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"), "not a PNG");

    let jpeg = page
        .screenshot_with(&ScreenshotOptions { format: ImageFormat::Jpeg, quality: Some(50), ..Default::default() })
        .await
        .unwrap();
    assert_eq!(jpeg[..3], [0xFF, 0xD8, 0xFF], "not a JPEG");

    let webp = page
        .screenshot_with(&ScreenshotOptions { format: ImageFormat::Webp, quality: Some(80), ..Default::default() })
        .await
        .unwrap();
    assert!(webp.len() >= 12 && &webp[..4] == b"RIFF" && &webp[8..12] == b"WEBP", "not a WebP");

    let err = page
        .screenshot_with(&ScreenshotOptions { quality: Some(50), ..Default::default() })
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("JPEG and WebP only"), "{err}");

    let box_jpeg = page
        .locator("#box")
        .screenshot_with(&ScreenshotOptions { format: ImageFormat::Jpeg, quality: Some(60), ..Default::default() })
        .await
        .unwrap();
    assert_eq!(box_jpeg[..3], [0xFF, 0xD8, 0xFF], "locator screenshot not a JPEG");

    // width|height|RGBA of the first pixel|RGBA of the last one.
    let check = |png: Vec<u8>| {
        let b64 = base64::engine::general_purpose::STANDARD.encode(png);
        format!(
            r#"(async () => {{
                const img = new Image(); img.src = 'data:image/png;base64,{b64}'; await img.decode();
                const c = document.createElement('canvas'); c.width = img.width; c.height = img.height;
                const g = c.getContext('2d'); g.drawImage(img, 0, 0);
                const px = (x, y) => [...g.getImageData(x, y, 1, 1).data].join(' ');
                return [img.width, img.height, px(0, 0), px(img.width - 1, img.height - 1)].join('|');
            }})()"#
        )
    };
    // The red box sits at y = 2000; scrolled to 1900 it is 100 px down the viewport.
    page.evaluate("scrollTo(0, 1900)").await.unwrap();
    let clip = Clip { x: 10.0, y: 100.0, width: 40.0, height: 20.0 };
    let red = page.screenshot_with(&ScreenshotOptions { clip: Some(clip), ..Default::default() }).await.unwrap();
    assert_eq!(page.evaluate(&check(red)).await.unwrap(), json!("40|20|255 0 0 255|255 0 0 255"));

    let clear = page
        .screenshot_with(&ScreenshotOptions { omit_background: true, ..Default::default() })
        .await
        .unwrap();
    let px = page.evaluate(&check(clear)).await.unwrap();
    assert!(px.as_str().unwrap().starts_with("400|300|0 0 0 0|"), "{px}");
    let white = page.screenshot().await.unwrap();
    let px = page.evaluate(&check(white)).await.unwrap();
    assert!(px.as_str().unwrap().starts_with("400|300|255 255 255 255|"), "{px}");

    drop(page);
    eng.shutdown(Duration::from_secs(5)).await.unwrap();
}

/// Per-host limits reach `goto`: with one page per host, a second page waits until the first
/// leaves, and navigations to a host start the configured delay apart.
#[tokio::test(flavor = "multi_thread")]
async fn per_host_limits_gate_goto() {
    let srv = benchmark_server::spawn("127.0.0.1:0").await.unwrap();
    let eng = BrowserEngine::builder()
        .max_browsers(1)
        .max_contexts_per_browser(2)
        .max_concurrency_per_host(1)
        .min_delay_per_host(Duration::from_millis(300))
        .build()
        .await
        .unwrap();
    let first = eng.acquire().await.unwrap();
    let second = eng.acquire().await.unwrap();
    let start = std::time::Instant::now();
    first.goto(&srv.base_url).await.unwrap();
    first.goto(&srv.base_url).await.unwrap();
    assert!(start.elapsed() >= Duration::from_millis(300), "{:?}", start.elapsed());

    // The wait for the place counts against the navigation timeout, so it fails instead of
    // hanging while the host stays full.
    second.set_default_navigation_timeout(Duration::from_millis(300));
    let gave_up = std::time::Instant::now();
    let err = second.goto(&srv.base_url).await.unwrap_err();
    assert!(err.is_timeout(), "{err}");
    assert!(gave_up.elapsed() < Duration::from_secs(5), "{:?}", gave_up.elapsed());
    second.set_default_navigation_timeout(Duration::from_secs(30));

    let url = srv.base_url.clone();
    let waiting = tokio::spawn(async move {
        second.goto(&url).await.unwrap();
        second
    });
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(!waiting.is_finished(), "a second page got onto a host limited to one");
    drop(first);
    let second = tokio::time::timeout(Duration::from_secs(20), waiting)
        .await
        .expect("the freed place was never taken")
        .unwrap();
    drop(second);
    eng.shutdown(Duration::from_secs(5)).await.unwrap();
}

/// boundingBox needs no scrolling and is relative to the top-level viewport; evaluate runs in
/// the page's own world, so page globals are there.
#[tokio::test(flavor = "multi_thread")]
async fn bounding_box_and_element_evaluate() {
    let eng = engine(1, 1).await;
    let page = eng.acquire_job(&JobOptions::default().viewport(800, 600)).await.unwrap();
    page.goto(concat!(
        "data:text/html,<body style='margin:0'><script>window.secret = 42</script>",
        "<input id=q value=hello style='position:absolute;left:30px;top:40px;width:100px;height:20px;border:0;padding:0'>",
        "<p id=gone style='display:none'>x</p>",
        "<iframe style='position:absolute;left:200px;top:100px;border:0' srcdoc=\"<body style='margin:0'>",
        "<div id=inner style='margin:7px;width:10px;height:10px'></div>\"></iframe>",
    ))
    .await
    .unwrap();

    let b = page.locator("#q").bounding_box().await.unwrap().unwrap();
    assert_eq!((b.x, b.y, b.width, b.height), (30.0, 40.0, 100.0, 20.0));
    assert!(page.locator("#gone").bounding_box().await.unwrap().is_none());
    let inner = page.frame_locator("iframe").locator("#inner").bounding_box().await.unwrap().unwrap();
    assert_eq!((inner.x, inner.y, inner.width), (207.0, 107.0, 10.0));

    let q = page.locator("#q");
    assert_eq!(q.evaluate("(el, n) => el.value.length + n", Some(json!(10))).await.unwrap(), json!(15));
    assert_eq!(q.evaluate("el => window.secret", None).await.unwrap(), json!(42));
    assert_eq!(q.evaluate("async el => el.id.toUpperCase()", None).await.unwrap(), json!("Q"));
    let err = q.evaluate("el => { throw new Error('nope') }", None).await.unwrap_err().to_string();
    assert!(err.contains("nope"), "{err}");
}

/// Console calls and uncaught errors are kept for the job to check, including those from an
/// iframe in another process; a bad URL names itself in the error.
#[tokio::test(flavor = "multi_thread")]
async fn console_messages_and_page_errors() {
    use axum::{response::Html, routing::get, Router};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let top = format!(
        r#"<!doctype html><script>console.log('hello', 3, null); console.error('bad');
        setTimeout(() => null.boom, 0); window.open('/popup')</script>
        <iframe src="http://localhost:{port}/frame"></iframe>"#
    );
    let app = Router::new()
        .route("/", get(move || async move { Html(top) }))
        .route("/frame", get(|| async { Html("<script>console.warn('from the iframe')</script>") }))
        .route("/popup", get(|| async { Html("<script>console.info('from the popup')</script>") }));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let eng = engine(1, 1).await;
    let page = eng.acquire().await.unwrap();
    let mut popups = page.subscribe_popups();
    page.goto(&format!("http://127.0.0.1:{port}/")).await.unwrap();
    let popup = tokio::time::timeout(Duration::from_secs(10), popups.recv())
        .await
        .expect("popup within 10s")
        .expect("popup channel open");
    // Events arrive on their own schedule; give them a moment.
    for _ in 0..100 {
        if page.console_messages().len() >= 3
            && !page.page_errors().is_empty()
            && !popup.console_messages().is_empty()
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let console: Vec<(String, String)> = page.console_messages().into_iter().map(|m| (m.kind, m.text)).collect();
    let wanted = [("log", "hello 3 null"), ("error", "bad"), ("warning", "from the iframe")];
    for want in wanted {
        assert!(console.contains(&(want.0.into(), want.1.into())), "{want:?} not in {console:?}");
    }
    assert!(
        !console.contains(&("info".into(), "from the popup".into())),
        "popup console leaked into opener: {console:?}"
    );
    let popup_console: Vec<(String, String)> = popup.console_messages().into_iter().map(|m| (m.kind, m.text)).collect();
    assert!(
        popup_console.contains(&("info".into(), "from the popup".into())),
        "popup console missing from popup PageLog: {popup_console:?}"
    );
    let errors = page.page_errors();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0].name, "TypeError");
    assert!(errors[0].message.contains("null"), "{:?}", errors[0]);

    let err = page.goto("not a url").await.unwrap_err().to_string();
    assert!(err.contains("Cannot navigate to invalid URL: not a url"), "{err}");
}

/// page.route: the job fulfills, changes or aborts requests; one it drops continues, and blocked
/// resource types never reach it.
#[tokio::test(flavor = "multi_thread")]
async fn intercept_requests() {
    use fluxwright::{Fulfill, Overrides};

    let srv = benchmark_server::spawn("127.0.0.1:0").await.unwrap();
    let eng = engine(1, 1).await;
    let page = eng.acquire_job(&JobOptions { block_images: true, ..JobOptions::default() }).await.unwrap();
    let mut requests = page.intercept().await.unwrap();
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let log = seen.clone();
    tokio::spawn(async move {
        while let Some(req) = requests.recv().await {
            let last = req.url.rsplit('/').next().unwrap_or("").to_string();
            log.lock().unwrap().push(format!("{} {last}", req.resource_type));
            match last.as_str() {
                "api" => {
                    let json = ("content-type".to_string(), "application/json".to_string());
                    let body = br#"{"ok":true}"#.to_vec();
                    req.fulfill(Fulfill { status: Some(201), headers: vec![json], body }).await.unwrap();
                }
                "headers" => {
                    // Lower-cased, as Playwright gives them.
                    let ua = req.headers.iter().any(|(k, _)| k == "user-agent");
                    log.lock().unwrap().push(format!("lower-case user-agent {ua}"));
                    let mut headers = req.headers.clone();
                    headers.push(("x-test".into(), "from-route".into()));
                    req.continue_with(Overrides { headers: Some(headers), ..Default::default() }).await.unwrap();
                }
                "bad-reply" => {
                    // Chrome rejects the header name; the request must still go through.
                    let bad = Fulfill { status: Some(200), headers: vec![("bad name".into(), "x".into())], body: vec![] };
                    let rejected = req.fulfill(bad).await.is_err();
                    log.lock().unwrap().push(format!("bad reply rejected {rejected}"));
                }
                "nope" => req.abort("connectionrefused").await.unwrap(),
                _ => {} // dropped: it continues
            }
        }
    });

    page.goto(&format!("{}/headers", srv.base_url)).await.unwrap();
    let text = page.evaluate("document.body.innerText").await.unwrap();
    assert!(text.as_str().unwrap().ends_with("\nfrom-route"), "{text}");
    let api = page.evaluate("fetch('/api').then(async r => r.status + ' ' + await r.text())").await.unwrap();
    assert_eq!(api, json!("201 {\"ok\":true}"));
    let nope = page.evaluate("fetch('/nope').then(() => 'loaded', () => 'failed')").await.unwrap();
    assert_eq!(nope, json!("failed"));
    let bad = page.evaluate("fetch('/bad-reply').then(r => 'answered')").await.expect("request stayed paused");
    assert_eq!(bad, json!("answered"));
    assert_eq!(page.evaluate("fetch('/set-cookie').then(r => r.status)").await.unwrap(), json!(200));
    page.evaluate("new Promise(r => { const i = new Image(); i.onload = i.onerror = r; i.src = '/pic.png' })")
        .await
        .unwrap();
    let seen = seen.lock().unwrap().clone();
    // Chrome reports fetch() as xhr at this stage.
    for want in [
        "document headers",
        "xhr api",
        "xhr nope",
        "xhr set-cookie",
        "lower-case user-agent true",
        "bad reply rejected true",
    ] {
        assert!(seen.iter().any(|s| s == want), "{want} not in {seen:?}");
    }
    assert!(!seen.iter().any(|s| s.starts_with("image")), "a blocked image reached the job: {seen:?}");
}

/// A download lands in the page's own temporary folder, reaches only that page, saves where the
/// job wants, and is cleaned up with the page.
#[tokio::test(flavor = "multi_thread")]
async fn downloads() {
    use axum::{http::header, response::Html, routing::get, Router};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = Router::new()
        .route("/", get(|| async { Html(r#"<a id=dl href="/report">Get report</a>"#) }))
        .route(
            "/report",
            get(|| async { ([(header::CONTENT_DISPOSITION, "attachment; filename=\"report.csv\"")], "a,b\n1,2\n") }),
        );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let eng = engine(1, 2).await;
    let page = eng.acquire().await.unwrap();
    let other = eng.acquire().await.unwrap();
    page.goto(&format!("http://127.0.0.1:{port}/")).await.unwrap();
    page.click("#dl").await.unwrap(); // waiting after the click is fine: finished downloads queue up
    let d = page.wait_for_download(Duration::from_secs(10)).await.unwrap();
    assert_eq!(d.suggested_filename, "report.csv");
    assert!(d.url.ends_with("/report"), "{}", d.url);
    let dest = std::env::temp_dir().join(format!("fluxwright-test-{}", std::process::id())).join("nested").join("r.csv");
    d.save_as(&dest).unwrap();
    assert_eq!(std::fs::read_to_string(&dest).unwrap(), "a,b\n1,2\n");
    assert!(other.wait_for_download(Duration::from_millis(500)).await.is_err(), "another page saw the download");

    let temp = d.path.clone();
    assert!(temp.exists());
    drop(page);
    assert!(!temp.exists(), "the download folder outlived the page");
    let _ = std::fs::remove_dir_all(dest.parent().unwrap().parent().unwrap());
}

/// Console messages and uncaught errors as they happen, for page.on('console' | 'pageerror').
#[tokio::test(flavor = "multi_thread")]
async fn logs_as_they_happen() {
    use fluxwright::LogEntry;

    let eng = engine(1, 1).await;
    let page = eng.acquire().await.unwrap();
    let mut logs = page.subscribe_logs();
    page.goto("data:text/html,<script>console.info('one'); setTimeout(() => { throw new RangeError('two') })</script>")
        .await
        .unwrap();
    let mut got = Vec::new();
    while got.len() < 2 {
        let entry = tokio::time::timeout(Duration::from_secs(5), logs.recv()).await.expect("nothing within 5 s").expect("open");
        got.push(match entry {
            LogEntry::Console(m) => format!("{} {}", m.kind, m.text),
            LogEntry::Error(e) => format!("{} {}", e.name, e.message),
        });
    }
    assert_eq!(got, ["info one", "RangeError two"]);
}

/// Log in once, start the next job from the saved state, and the job after that from nothing.
#[tokio::test(flavor = "multi_thread")]
async fn storage_state_round_trip() {
    let srv = benchmark_server::spawn("127.0.0.1:0").await.unwrap();
    let eng = engine(1, 2).await;
    let first = eng.acquire().await.unwrap();
    first.goto(&format!("{}/set-cookie", srv.base_url)).await.unwrap();
    // A partitioned (CHIPS) cookie too: it must come back in the same partition.
    first
        .evaluate("localStorage.setItem('token', 'abc'); document.cookie = 'chip=1; Secure; Partitioned; SameSite=None; Path=/'")
        .await
        .unwrap();
    let state = first.storage_state().await.unwrap();
    drop(first);
    assert!(state.cookies.iter().any(|c| c.name == "fw" && c.value == "secret"), "{state:?}");
    let chip = state.cookies.iter().find(|c| c.name == "chip").expect("partitioned cookie saved");
    assert!(chip.partition_key.is_some(), "{chip:?}");
    assert_eq!(state.origins.len(), 1);
    assert_eq!(state.origins[0].origin, srv.base_url);

    // Through JSON, the way a saved file goes.
    let state: StorageState = serde_json::from_str(&serde_json::to_string(&state).unwrap()).unwrap();
    let restored = eng.acquire_job(&JobOptions::default().storage_state(state)).await.unwrap();
    restored.goto(&format!("{}/show-cookie", srv.base_url)).await.unwrap();
    let both = "[document.cookie.split('; ').sort().join(';'), localStorage.getItem('token')].join('|')";
    assert_eq!(restored.evaluate(both).await.unwrap(), json!("chip=1;fw=secret|abc"));
    // Visible either way; only a second export shows it went back into its partition.
    let again = restored.storage_state().await.unwrap();
    let chip_again = again.cookies.iter().find(|c| c.name == "chip").expect("restored");
    assert_eq!(chip_again.partition_key, chip.partition_key);
    // The page's own change survives a reload: the saved value is restored only once.
    restored.evaluate("localStorage.removeItem('token')").await.unwrap();
    restored.goto(&format!("{}/show-cookie", srv.base_url)).await.unwrap();
    assert_eq!(restored.evaluate("localStorage.getItem('token')").await.unwrap(), json!(null));
    drop(restored);

    let fresh = eng.acquire().await.unwrap();
    fresh.goto(&format!("{}/show-cookie", srv.base_url)).await.unwrap();
    assert_eq!(fresh.evaluate(both).await.unwrap(), json!("|"));
}

/// Node's garbage collector drops a page that was never closed on its own thread, outside any
/// runtime. That must not panic, and the slot must still come back.
#[test]
fn lease_dropped_outside_runtime_frees_its_slot() {
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let eng = rt
        .block_on(
            BrowserEngine::builder()
                .max_browsers(1)
                .max_contexts_per_browser(1)
                .acquire_timeout(Duration::from_secs(20))
                .build(),
        )
        .expect("engine");
    let lease = rt.block_on(eng.acquire()).expect("first lease");
    drop(lease);
    let again = rt.block_on(eng.acquire());
    assert!(again.is_ok(), "the dropped lease kept its slot: {:?}", again.err());
    rt.block_on(async move {
        drop(again);
        eng.shutdown(Duration::from_secs(5)).await.unwrap();
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cookie_set_in_one_job_not_visible_in_next() {
    let srv = benchmark_server::spawn("127.0.0.1:0").await.unwrap();
    let eng = engine(1, 2).await;
    let set = format!("{}/set-cookie", srv.base_url);
    let show = format!("{}/show-cookie", srv.base_url);

    eng.run(JobOptions::default(), {
        let set = set.clone();
        move |page| {
            let set = set.clone();
            async move {
                page.goto(&set).await?;
                Ok(())
            }
        }
    })
    .await
    .unwrap();

    let cookie = eng
        .run(JobOptions::default(), {
            let show = show.clone();
            move |page| {
                let show = show.clone();
                async move {
                    page.goto(&show).await?;
                    page.evaluate("document.cookie").await
                }
            }
        })
        .await
        .unwrap();
    let cookie = cookie.as_str().unwrap_or("");
    assert!(
        !cookie.contains("secret"),
        "cookie leaked across jobs: {cookie}"
    );
    eng.shutdown(Duration::from_secs(5)).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn queue_full_error_mode() {
    let _srv = benchmark_server::spawn("127.0.0.1:0").await.unwrap();
    let eng = BrowserEngine::builder()
        .max_browsers(1)
        .max_contexts_per_browser(1)
        .queue_capacity(1)
        .queue_full_mode(QueueFullMode::Error)
        .acquire_timeout(Duration::from_secs(60))
        .build()
        .await
        .unwrap();

    let a = eng.acquire().await.expect("first lease");
    let eng2 = eng.clone();
    let queued = tokio::spawn(async move { eng2.acquire().await });
    let start = std::time::Instant::now();
    loop {
        if eng.metrics().await.queued_requests >= 1 {
            break;
        }
        if start.elapsed() > Duration::from_secs(10) {
            panic!("second acquire never entered the queue");
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let third = eng.acquire().await;
    assert!(matches!(third, Err(fluxwright::Error::QueueFull)));
    drop(a);
    let _ = queued.await;
    eng.shutdown(Duration::from_secs(5)).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn queue_full_wait_mode() {
    let srv = benchmark_server::spawn("127.0.0.1:0").await.unwrap();
    let base = srv.base_url.clone();
    let eng = BrowserEngine::builder()
        .max_browsers(1)
        .max_contexts_per_browser(1)
        .queue_capacity(1)
        .queue_full_mode(QueueFullMode::Wait)
        .acquire_timeout(Duration::from_secs(30))
        .build()
        .await
        .unwrap();

    let held = eng.acquire().await.unwrap();
    let eng2 = eng.clone();
    let waiter = tokio::spawn(async move { eng2.acquire().await });
    tokio::time::sleep(Duration::from_millis(150)).await;
    drop(held);
    let page = waiter.await.unwrap().expect("waited for slot");
    page.goto(&format!("{base}/")).await.unwrap();
    drop(page);
    eng.shutdown(Duration::from_secs(5)).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn recycle_by_job_count() {
    let srv = benchmark_server::spawn("127.0.0.1:0").await.unwrap();
    let url = format!("{}/", srv.base_url);
    let eng = BrowserEngine::builder()
        .max_browsers(1)
        .max_contexts_per_browser(1)
        .recycle_after_jobs(1)
        .build()
        .await
        .unwrap();

    for _ in 0..2 {
        let url = url.clone();
        eng.run(JobOptions::default(), move |page| {
            let url = url.clone();
            async move {
                page.goto(&url).await?;
                Ok(())
            }
        })
        .await
        .unwrap();
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    let snap = eng.metrics().await;
    assert!(
        snap.recycle_count >= 1,
        "expected recycle, got {}",
        snap.recycle_count
    );
    eng.shutdown(Duration::from_secs(5)).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn recycle_by_rss_threshold() {
    let srv = benchmark_server::spawn("127.0.0.1:0").await.unwrap();
    let url = format!("{}/", srv.base_url);
    let eng = BrowserEngine::builder()
        .max_browsers(1)
        .max_contexts_per_browser(1)
        .recycle_rss_mb(1)
        .recycle_after_jobs(u64::MAX)
        .build()
        .await
        .unwrap();

    eng.run(JobOptions::default(), {
        let url = url.clone();
        move |page| {
            let url = url.clone();
            async move {
                page.goto(&url).await?;
                Ok(())
            }
        }
    })
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(800)).await;
    let snap = eng.metrics().await;
    assert!(
        snap.recycle_count >= 1,
        "expected rss recycle, got {}",
        snap.recycle_count
    );
    eng.shutdown(Duration::from_secs(5)).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_with_leases_in_flight() {
    let srv = benchmark_server::spawn("127.0.0.1:0").await.unwrap();
    let url = format!("{}/", srv.base_url);
    let eng = engine(1, 2).await;
    let page = eng.acquire().await.unwrap();
    page.goto(&url).await.unwrap();
    let eng2 = eng.clone();
    let stop = tokio::spawn(async move {
        eng2.shutdown(Duration::from_secs(8)).await
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    drop(page);
    stop.await.unwrap().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn kill_browser_mid_job_retries() {
    let srv = benchmark_server::spawn("127.0.0.1:0").await.unwrap();
    let slow = format!("{}/slow", srv.base_url);
    let home = format!("{}/", srv.base_url);
    let eng = BrowserEngine::builder()
        .max_browsers(2)
        .max_contexts_per_browser(2)
        .acquire_timeout(Duration::from_secs(45))
        .build()
        .await
        .unwrap();

    let first = Arc::new(AtomicBool::new(true));
    let result = eng
        .run(JobOptions::default().retries(2), {
            let first = first.clone();
            let slow = slow.clone();
            let home = home.clone();
            move |page| {
                let first = first.clone();
                let slow = slow.clone();
                let home = home.clone();
                async move {
                    if first.swap(false, Ordering::SeqCst) {
                        let pid = page.browser_pid();
                        tokio::spawn(async move {
                            tokio::time::sleep(Duration::from_millis(400)).await;
                            kill_pid(pid);
                        });
                        page.goto(&slow).await?;
                    } else {
                        page.goto(&home).await?;
                    }
                    Ok(())
                }
            }
        })
        .await;
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(eng.metrics().await.job_retry_count, 1);
    eng.shutdown(Duration::from_secs(5)).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn page_actions() {
    let eng = BrowserEngine::builder()
        .max_browsers(1)
        .action_timeout(Duration::from_secs(2))
        .build()
        .await
        .unwrap();
    let page = eng.acquire().await.unwrap();
    // No '#' or '%' in the markup: it goes into a data: URL unencoded.
    page.goto(concat!(
        "data:text/html,<title>start</title><body style='margin:0'>",
        "<div style='height:3000px'></div>",
        "<button id='far' onclick=\"document.title='far'\">far</button>",
        "<button id='dis' disabled>disabled</button>",
        "<div style='height:500px'></div>"
    ))
    .await
    .unwrap();

    page.click("#far").await.unwrap();
    assert_eq!(page.title().await.unwrap(), "far", "below-the-fold click missed");

    page.wait_for_selector("#dis")
        .await
        .expect("visible but disabled satisfies wait_for_selector");

    let err = page.wait_for_selector("#nope").await.unwrap_err().to_string();
    assert!(err.contains("no element matches selector"), "{err}");
    let err = page.click("button[").await.unwrap_err().to_string();
    assert!(err.contains("invalid selector"), "{err}");

    let err = page.evaluate("null.x").await.unwrap_err().to_string();
    assert!(err.contains("TypeError") && !err.contains("exceptionId"), "{err}");

    page.set_viewport_size(400, 300).await.unwrap();
    assert_eq!(page.evaluate("innerWidth").await.unwrap(), 400);
    let png = page.screenshot_full_page().await.unwrap();
    let height = u32::from_be_bytes(png[20..24].try_into().unwrap()); // IHDR height
    assert!(height > 3000, "full-page screenshot is {height}px tall");

    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port(); // listener dropped: port now refuses
    let err = page
        .goto(&format!("http://127.0.0.1:{port}/"))
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("net::ERR_"), "{err}");

    drop(page);
    eng.shutdown(Duration::from_secs(5)).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn goto_wait_until() {
    let srv = benchmark_server::spawn("127.0.0.1:0").await.unwrap();
    let eng = BrowserEngine::builder()
        .max_browsers(1)
        .navigation_timeout(Duration::from_secs(3))
        .build()
        .await
        .unwrap();
    let page = eng.acquire().await.unwrap();
    // The image takes 30 s: DOMContentLoaded fires at once, load does not.
    let url = format!("{}/slow-subresource", srv.base_url);

    let t = std::time::Instant::now();
    page.goto_with(&url, WaitUntil::DomContentLoaded).await.unwrap();
    assert!(t.elapsed() < Duration::from_secs(2), "domcontentloaded took {:?}", t.elapsed());
    assert_eq!(page.title().await.unwrap(), "dcl");

    let err = page.goto(&url).await.unwrap_err().to_string();
    assert!(err.contains("timed out"), "load must wait for the image: {err}");

    page.goto_with(&url, WaitUntil::Commit).await.unwrap();

    let t = std::time::Instant::now();
    page.goto_with(&format!("{}/", srv.base_url), WaitUntil::NetworkIdle)
        .await
        .unwrap();
    assert!(t.elapsed() >= Duration::from_millis(500), "networkidle returned after {:?}", t.elapsed());
    assert_eq!(page.title().await.unwrap(), "home");

    drop(page);
    eng.shutdown(Duration::from_secs(5)).await.unwrap();
}

/// getByRole / getByText, and elements inside a same-origin and a cross-origin iframe.
#[tokio::test(flavor = "multi_thread")]
async fn selectors_and_frames() {
    use axum::{response::Html, routing::get, Router};

    // The cross-origin frame is on `localhost`, the page on 127.0.0.1: a different site, so
    // Chrome runs it in its own process (an OOPIF) with its own CDP session.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let top = format!(
        r#"<!doctype html><title>top</title>
        <h1>Welcome back</h1>
        <p>Hello <b>World</b></p>
        <button onclick="document.title='draft'">Save draft</button>
        <button onclick="document.title='saved'">Save</button>
        <button style="display:none">Ghost</button>
        <label for="email">Email</label><input id="email">
        <div style="height:1500px"></div>
        <iframe id="same" src="/inner"></iframe>
        <iframe id="cross" src="http://localhost:{port}/inner"></iframe>"#
    );
    const INNER: &str = r#"<!doctype html><title>inner</title>
        <input aria-label="Code"><p id="out">idle</p>
        <button onclick="document.getElementById('out').textContent =
            'clicked ' + document.querySelector('input').value">Inner</button>"#;
    let app = Router::new()
        .route("/", get(move || async move { Html(top) }))
        .route("/inner", get(|| async { Html(INNER) }));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let eng = BrowserEngine::builder()
        .max_browsers(1)
        .action_timeout(Duration::from_secs(2))
        .build()
        .await
        .unwrap();
    let page = eng.acquire().await.unwrap();
    page.goto(&format!("http://127.0.0.1:{port}/")).await.unwrap();

    // Strict mode on Locator rejects ambiguous substring match ("Save draft" and "Save");
    // `.first()` narrows to a single match.
    let err = page.get_by_role("button", Some("save"), false).click().await.unwrap_err().to_string();
    assert!(err.contains("strict mode violation"), "got {err}");
    page.get_by_role("button", Some("save"), false).first().click().await.unwrap();
    assert_eq!(page.title().await.unwrap(), "draft");
    page.get_by_role("button", Some("Save"), true).click().await.unwrap();
    assert_eq!(page.title().await.unwrap(), "saved");

    let heading = page.get_by_role("heading", Some("welcome"), false);
    assert_eq!(heading.text_content().await.unwrap().as_deref(), Some("Welcome back"));
    // The deepest element wins: <b>, not <p>.
    assert_eq!(page.get_by_text("world", false).text_content().await.unwrap().as_deref(), Some("World"));
    assert!(page.get_by_text("hello world", true).wait().await.is_err(), "exact is case-sensitive");

    page.get_by_role("textbox", Some("Email"), false).fill("a@b.co").await.unwrap();
    assert_eq!(page.evaluate("document.querySelector('#email').value").await.unwrap(), "a@b.co");

    let err = page.get_by_role("button", Some("Ghost"), false).click().await.unwrap_err().to_string();
    assert!(err.contains("no element matches"), "hidden elements never match a role: {err}");

    for frame in ["#same", "#cross"] {
        let f = page.frame_locator(frame);
        f.get_by_role("textbox", Some("code"), false).fill("42").await.unwrap();
        f.get_by_role("button", Some("Inner"), true).click().await.unwrap();
        let out = f.locator("#out").text_content().await.unwrap();
        assert_eq!(out.as_deref(), Some("clicked 42"), "in {frame}");
    }

    drop(page);
    eng.shutdown(Duration::from_secs(5)).await.unwrap();
}

/// Scaled and rotated iframes, same-site and cross-site (its own process): clicks land on the
/// element and boxes are the element's box on screen, as in Playwright.
#[tokio::test(flavor = "multi_thread")]
async fn transformed_frames() {
    use axum::{response::Html, routing::get, Router};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    // scale(0.5) rotate(90deg) about the top-left corner: (x, y) inside lands on
    // (left - y / 2, top + x / 2).
    const FRAME: &str = "position:absolute;top:50px;width:300px;height:200px;border:0;\
        transform:scale(0.5) rotate(90deg);transform-origin:0 0";
    let top = format!(
        r#"<!doctype html><body style="margin:0">
        <iframe id="same" src="/inner" style="{FRAME};left:400px"></iframe>
        <iframe id="cross" src="http://localhost:{port}/inner" style="{FRAME};left:700px"></iframe>"#
    );
    const INNER: &str = r#"<!doctype html><body style="margin:0">
        <button style="position:absolute;left:20px;top:30px;width:60px;height:40px;border:0;padding:0"
            onclick="this.textContent = 'hit'">Go</button>"#;
    let app = Router::new()
        .route("/", get(move || async move { Html(top) }))
        .route("/inner", get(|| async { Html(INNER) }));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let eng = BrowserEngine::builder()
        .max_browsers(1)
        .action_timeout(Duration::from_secs(3))
        .build()
        .await
        .unwrap();
    let page = eng.acquire_job(&JobOptions::default().viewport(800, 600)).await.unwrap();
    page.goto(&format!("http://127.0.0.1:{port}/")).await.unwrap();

    for (frame, left) in [("#same", 400.0), ("#cross", 700.0)] {
        let button = page.frame_locator(frame).locator("button");
        let b = button.bounding_box().await.unwrap().unwrap();
        let got = [b.x, b.y, b.width, b.height].map(|v| (v * 10.0).round() / 10.0);
        assert_eq!(got, [left - 35.0, 60.0, 20.0, 30.0], "box in {frame}");
        let png = button.screenshot().await.unwrap();
        let size = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap());
        assert_eq!((size(16), size(20)), (20, 30), "screenshot in {frame}");
        button.click().await.unwrap();
        assert_eq!(button.text_content().await.unwrap().as_deref(), Some("hit"), "click in {frame}");
    }

    drop(page);
    eng.shutdown(Duration::from_secs(5)).await.unwrap();
}

/// block_images must hold in cross-origin iframes (their own CDP sessions) and on every job
/// on a browser, and leave no per-job task behind.
#[tokio::test(flavor = "multi_thread")]
async fn blocking_covers_cross_origin_frames() {
    use axum::{http::header, response::Html, routing::get, Router};
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    let hits = Arc::new(AtomicUsize::new(0));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    // Each document marks itself done once its image loads or fails.
    const IMG: &str = r#"<img src="/img.png" onload="document.body.dataset.done=1" onerror="document.body.dataset.done=1">"#;
    let top = format!(r#"<!doctype html><body>{IMG}<iframe src="http://localhost:{port}/frame"></iframe>"#);
    let counter = hits.clone();
    let app = Router::new()
        .route("/", get(move || async move { Html(top) }))
        .route("/frame", get(|| async { Html(format!("<!doctype html><body>{IMG}")) }))
        .route(
            "/img.png",
            get(move || {
                counter.fetch_add(1, SeqCst);
                async { ([(header::CONTENT_TYPE, "image/png")], "not really a png") }
            }),
        );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let eng = BrowserEngine::builder().max_browsers(1).build().await.unwrap();
    let url = format!("http://127.0.0.1:{port}/");
    let load = |opts: JobOptions| {
        let url = url.clone();
        eng.run(opts, move |page| {
            let url = url.clone();
            async move {
                page.goto(&url).await?;
                page.wait_for_selector("body[data-done]").await?;
                page.frame_locator("iframe").locator("body[data-done]").wait().await?;
                Ok(())
            }
        })
    };

    for _ in 0..3 {
        let opts = JobOptions { block_images: true, ..JobOptions::default() };
        load(opts).await.unwrap();
    }
    assert_eq!(hits.load(SeqCst), 0, "images fetched despite block_images");

    load(JobOptions::default()).await.unwrap();
    assert_eq!(hits.load(SeqCst), 2, "control run: page and cross-origin frame each fetch the image");
    eng.shutdown(Duration::from_secs(5)).await.unwrap();
}

/// An unhandled dialog used to block every call on the page until it timed out.
#[tokio::test(flavor = "multi_thread")]
async fn dialogs_do_not_block() {
    let eng = BrowserEngine::builder()
        .max_browsers(1)
        .action_timeout(Duration::from_secs(3))
        .navigation_timeout(Duration::from_secs(5))
        .build()
        .await
        .unwrap();
    let page = eng.acquire().await.unwrap();
    page.goto("data:text/html,<title>d</title><body style='height:400px'>x</body>").await.unwrap();

    assert_eq!(page.evaluate("alert('hi'); 42").await.unwrap(), 42);
    assert_eq!(page.evaluate("confirm('sure?')").await.unwrap(), false, "confirm is dismissed");
    assert_eq!(page.evaluate("prompt('name?')").await.unwrap(), serde_json::Value::Null);

    // beforeunload is accepted, so a "leave this page?" handler cannot pin the page. Chrome
    // only asks after a user gesture, hence the click.
    page.evaluate("window.onbeforeunload = e => { e.preventDefault(); e.returnValue = ''; }; 1")
        .await
        .unwrap();
    page.click("body").await.unwrap();
    page.goto("about:blank").await.unwrap();

    drop(page);
    eng.shutdown(Duration::from_secs(5)).await.unwrap();
}

/// Selector code runs in an isolated world, so a page that patches DOM APIs (anti-bot
/// scripts do) cannot break clicks, fills or waits.
#[tokio::test(flavor = "multi_thread")]
async fn page_scripts_cannot_break_selectors() {
    let eng = BrowserEngine::builder()
        .max_browsers(1)
        .action_timeout(Duration::from_secs(3))
        .build()
        .await
        .unwrap();
    let page = eng.acquire().await.unwrap();
    page.goto(concat!(
        "data:text/html,<title>t</title>",
        "<button onclick=\"document.title='clicked'\">Go</button><input aria-label='Name'>",
        "<script>document.querySelector = () => null; document.querySelectorAll = () => [];",
        "Element.prototype.getBoundingClientRect = () => new DOMRect(0, 0, 0, 0);</script>"
    ))
    .await
    .unwrap();

    page.get_by_role("button", Some("Go"), true).click().await.unwrap();
    assert_eq!(page.title().await.unwrap(), "clicked");
    page.fill("input", "ok").await.unwrap();
    assert_eq!(page.get_by_role("textbox", Some("Name"), true).text_content().await.unwrap().as_deref(), Some(""));
    // evaluate still runs in the page's own world, where the patch is visible.
    assert_eq!(page.evaluate("document.querySelector('input')").await.unwrap(), serde_json::Value::Null);

    drop(page);
    eng.shutdown(Duration::from_secs(5)).await.unwrap();
}

/// A proxy per job, with credentials, next to direct jobs on the same browser.
#[tokio::test(flavor = "multi_thread")]
async fn proxy_per_job() {
    use axum::http::{header, HeaderMap, StatusCode};
    use axum::response::{Html, IntoResponse};
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    // A forward proxy that wants user:pass and answers every request itself, so a host
    // that does not exist (fluxwright.invalid) loads only through it.
    // A fresh password each run, so no credential is written in the code.
    use base64::Engine;
    use std::hash::{BuildHasher, Hasher};
    let pass = format!("{:016x}", std::collections::hash_map::RandomState::new().build_hasher().finish());
    let expected = format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(format!("user:{pass}"))
    );
    let challenges = Arc::new(AtomicUsize::new(0));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy = format!("http://{}", listener.local_addr().unwrap());
    let seen = challenges.clone();
    let app = axum::Router::new().fallback(move |headers: HeaderMap| {
        let seen = seen.clone();
        let expected = expected.clone();
        async move {
            if headers
                .get(header::PROXY_AUTHORIZATION)
                .is_some_and(|v| v.as_bytes() == expected.as_bytes())
            {
                Html("<title>via proxy</title>").into_response()
            } else {
                seen.fetch_add(1, SeqCst);
                (StatusCode::PROXY_AUTHENTICATION_REQUIRED, [(header::PROXY_AUTHENTICATE, "Basic realm=\"fw\"")])
                    .into_response()
            }
        }
    });
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let eng = BrowserEngine::builder()
        .max_browsers(1)
        .navigation_timeout(Duration::from_secs(10))
        .build()
        .await
        .unwrap();
    let title = |opts: JobOptions| {
        eng.run(opts.retries(0), |page| async move {
            page.goto("http://fluxwright.invalid/").await?;
            page.title().await
        })
    };

    let good = JobOptions::default().proxy(Proxy::new(&proxy).auth("user", &pass));
    assert_eq!(title(good).await.unwrap(), "via proxy");

    let direct = title(JobOptions::default()).await;
    assert!(!matches!(direct.as_deref(), Ok("via proxy")), "a job without a proxy used it: {direct:?}");

    // Wrong credentials: answered once, then cancelled, instead of a 407 loop. (Chrome's own
    // requests, such as the favicon, meet the proxy without Fetch and give up by themselves.)
    challenges.store(0, SeqCst);
    let start = std::time::Instant::now();
    let bad = JobOptions::default().proxy(Proxy::new(&proxy).auth("user", format!("{pass}-wrong")));
    let bad = title(bad).await;
    assert!(!matches!(bad.as_deref(), Ok("via proxy")), "{bad:?}");
    assert!(start.elapsed() < Duration::from_secs(5), "wrong credentials took {:?}", start.elapsed());
    assert!(challenges.load(SeqCst) < 10, "{} proxy challenges: auth is looping", challenges.load(SeqCst));

    eng.shutdown(Duration::from_secs(5)).await.unwrap();
}

/// Review findings on PR #2: each used to misclick or fill silently.
#[tokio::test(flavor = "multi_thread")]
async fn actionability_edge_cases() {
    let eng = BrowserEngine::builder()
        .max_browsers(1)
        .action_timeout(Duration::from_secs(2))
        .build()
        .await
        .unwrap();
    let page = eng.acquire().await.unwrap();
    page.goto(concat!(
        "data:text/html,<title>t</title>",
        "<input type=button value=Save onclick=\"document.title='input'\">",
        "<span onclick=\"document.title='span'\">Save</span>",
        "<button onclick=\"document.title='img'\" style='padding:8px'><img alt=Upload></button>",
        "<fieldset disabled><button>Locked</button></fieldset>",
        "<div aria-disabled=true><button>Aria</button></div>",
        "<div id=ce contenteditable>old</div><h1>Head</h1>",
        "<input id=gone onfocus=\"this.replaceWith(document.createElement('input'))\">"
    ))
    .await
    .unwrap();

    // text= finds matches in DOM order, input buttons included.
    page.get_by_text("save", false).first().click().await.unwrap();
    assert_eq!(page.title().await.unwrap(), "input");
    // A button named by its image's alt text.
    page.get_by_role("button", Some("Upload"), true).click().await.unwrap();
    assert_eq!(page.title().await.unwrap(), "img");
    // Disabled through <fieldset disabled> or an ancestor's aria-disabled.
    for name in ["Locked", "Aria"] {
        let err = page.get_by_role("button", Some(name), true).click().await.unwrap_err().to_string();
        assert!(err.contains("disabled"), "{name}: {err}");
    }
    // fill replaces contenteditable content, refuses non-editable elements, and fails when
    // the page swaps the element out on focus instead of typing into nothing.
    page.fill("#ce", "new").await.unwrap();
    assert_eq!(page.evaluate("document.querySelector('#ce').textContent").await.unwrap(), "new");
    let err = page.fill("h1", "x").await.unwrap_err().to_string();
    assert!(err.contains("not an <input>"), "{err}");
    let err = page.fill("#gone", "x").await.unwrap_err().to_string();
    assert!(err.contains("removed after the click"), "{err}");

    // An overlay in the parent page covers the iframe: the click must not report success.
    page.goto(concat!(
        "data:text/html,<iframe id=f srcdoc='<button>In</button>'></iframe>",
        "<div style='position:fixed;inset:0;background:rgba(0,0,0,.1)'></div>"
    ))
    .await
    .unwrap();
    let err = page.frame_locator("#f").get_by_role("button", Some("In"), true).click().await.unwrap_err().to_string();
    assert!(err.contains("obscured by <div>"), "{err}");

    drop(page);
    eng.shutdown(Duration::from_secs(5)).await.unwrap();
}

/// Chrome sends each CDP message as one WebSocket frame; tungstenite's default 16 MiB frame
/// cap made a big screenshot kill the connection, and with it every job on that browser.
#[tokio::test(flavor = "multi_thread")]
async fn screenshot_larger_than_16_mib() {
    let eng = BrowserEngine::builder().max_browsers(1).build().await.unwrap();
    let page = eng.acquire().await.unwrap();
    page.goto("about:blank").await.unwrap();
    // Random pixels do not compress: 1280x8000 comes out around 30 MB of PNG, 40 MB as base64.
    page.evaluate(
        r#"(() => {
            const c = document.createElement('canvas');
            c.width = 1280; c.height = 8000; c.style.display = 'block';
            const ctx = c.getContext('2d'), img = ctx.createImageData(1280, 8000);
            for (let i = 0; i < img.data.length; i += 65536)
                crypto.getRandomValues(img.data.subarray(i, i + 65536));
            ctx.putImageData(img, 0, 0);
            document.body.style.margin = '0';
            document.body.appendChild(c);
        })()"#,
    )
    .await
    .unwrap();
    let png = page.screenshot_full_page().await.unwrap();
    assert!(png.len() > 16 << 20, "only {} bytes; the test page did not get big enough", png.len());
    assert_eq!(page.title().await.unwrap(), "", "connection still usable afterwards");
    drop(page);
    eng.shutdown(Duration::from_secs(5)).await.unwrap();
}

/// A crashed or hard-killed engine must take Chrome with it (job object on Windows;
/// PR_SET_PDEATHSIG and the DevTools pipe on Linux; the pipe on macOS), and its temp
/// profile must be swept afterwards.
#[tokio::test(flavor = "multi_thread")]
async fn chrome_dies_with_engine() {
    use std::io::{BufRead, BufReader};

    if std::env::var_os("FLUXWRIGHT_TEST_CHILD").is_some() {
        // Child: start Chrome, report its pid, wait to be killed.
        let eng = BrowserEngine::builder().max_browsers(1).build().await.unwrap();
        let page = eng.acquire().await.unwrap();
        println!("BROWSER_PID {}", page.browser_pid());
        tokio::time::sleep(Duration::from_secs(120)).await;
        return;
    }
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["chrome_dies_with_engine", "--exact", "--nocapture", "--test-threads=1"])
        .env("FLUXWRIGHT_TEST_CHILD", "1")
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let engine_pid = child.id();
    let browser_pid = BufReader::new(child.stdout.take().unwrap())
        .lines()
        .map_while(|l| l.ok())
        // libtest may print "test chrome_dies_with_engine ... " on the same line first.
        .find_map(|l| l.split("BROWSER_PID ").nth(1).and_then(|p| p.trim().parse::<u32>().ok()))
        .expect("child never reported a browser pid");
    child.kill().unwrap(); // TerminateProcess / SIGKILL: no destructor or kill_on_drop runs
    child.wait().unwrap();

    let alive = |pid: u32| {
        let mut sys = sysinfo::System::new().expect("sysinfo System");
        let pid = sysinfo::Pid::from_u32(pid);
        sys.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[pid]), true);
        sys.process(pid).is_some()
    };
    let start = std::time::Instant::now();
    while alive(browser_pid) {
        assert!(start.elapsed() < Duration::from_secs(10), "chrome {browser_pid} outlived its engine");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    let prefix = format!("fluxwright-{engine_pid}-");
    let leftovers = || {
        std::fs::read_dir(std::env::temp_dir())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(&prefix))
            .count()
    };
    let start = std::time::Instant::now();
    loop {
        fluxwright::sweep_stale_profiles(); // retried: Windows holds file locks briefly after exit
        if leftovers() == 0 {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "profile of dead engine not swept");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn two_hundred_leases_five_browsers_no_deadlock() {
    let srv = benchmark_server::spawn("127.0.0.1:0").await.unwrap();
    let url = format!("{}/", srv.base_url);
    // 50 slots for 200 leases: most leases queue, which is what exercises the wakeup path.
    // 200 tabs loading at once pushed single navigations near the 30 s timeout on Windows.
    let eng = BrowserEngine::builder()
        .max_browsers(5)
        .max_contexts_per_browser(10)
        .queue_capacity(256)
        .recycle_after_jobs(u64::MAX)
        .memory_ceiling_mb(32_768)
        .acquire_timeout(Duration::from_secs(180))
        .build()
        .await
        .unwrap();

    let mut joins = Vec::new();
    for _ in 0..200 {
        let eng = eng.clone();
        let url = url.clone();
        joins.push(tokio::spawn(async move {
            let page = eng.acquire().await?;
            page.goto(&url).await?;
            page.title().await?;
            drop(page);
            Ok::<_, fluxwright::Error>(())
        }));
    }
    for j in joins {
        j.await.unwrap().expect("lease");
    }
    eng.shutdown(Duration::from_secs(15)).await.unwrap();
}

/// A recycling browser no longer counts toward max_browsers: its replacement starts while its
/// last job runs. With one browser, nothing used to be served until that job ended.
#[tokio::test(flavor = "multi_thread")]
async fn recycling_does_not_stall_the_pool() {
    let eng = BrowserEngine::builder()
        .max_browsers(1)
        .max_contexts_per_browser(2)
        .recycle_after_jobs(1)
        .memory_ceiling_mb(16_384)
        .build()
        .await
        .unwrap();
    let held = eng.acquire().await.unwrap();
    // One finished job: the browser starts draining while `held` still runs on it.
    eng.acquire().await.unwrap().close().await.unwrap();
    let next = tokio::time::timeout(Duration::from_secs(20), eng.acquire())
        .await
        .expect("acquire waited for the draining browser's last job")
        .unwrap();
    assert_eq!(eng.browsers().await.len(), 2, "the replacement runs beside the draining browser");
    held.goto("about:blank").await.expect("the draining browser still serves its lease");
    held.close().await.unwrap();
    next.close().await.unwrap();
    eng.shutdown(Duration::from_secs(5)).await.unwrap();
}

/// A caller that timed out leaves the queue: it no longer fills queue_capacity, and no page is
/// built for it.
#[tokio::test(flavor = "multi_thread")]
async fn timed_out_waiters_leave_the_queue() {
    let eng = BrowserEngine::builder()
        .max_browsers(1)
        .max_contexts_per_browser(1)
        .queue_capacity(1)
        .queue_full_mode(QueueFullMode::Error)
        .memory_ceiling_mb(16_384)
        .build()
        .await
        .unwrap();
    let held = eng.acquire().await.unwrap();
    let gave_up = eng.acquire_with(fluxwright::Priority::Normal, Duration::from_millis(300)).await;
    assert!(matches!(gave_up, Err(fluxwright::Error::AcquireTimeout)), "{:?}", gave_up.err());
    // The queue holds one: with the timed-out caller still in it, this failed with QueueFull.
    let waiting = tokio::spawn({
        let eng = eng.clone();
        async move { eng.acquire_with(fluxwright::Priority::Normal, Duration::from_secs(30)).await }
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    held.close().await.unwrap();
    let lease = waiting.await.unwrap().expect("the live caller gets the page");
    lease.close().await.unwrap();
    eng.shutdown(Duration::from_secs(5)).await.unwrap();
}

/// Idle browsers close without new traffic (the pool only looked when a job came), but never
/// below min_browsers.
#[tokio::test(flavor = "multi_thread")]
async fn idle_browsers_close_without_traffic() {
    let eng = BrowserEngine::builder()
        .max_browsers(1)
        .idle_timeout(Duration::from_secs(1))
        .memory_ceiling_mb(16_384)
        .build()
        .await
        .unwrap();
    eng.acquire().await.unwrap().close().await.unwrap();
    assert_eq!(eng.browsers().await.len(), 1);
    let warm = BrowserEngine::builder()
        .min_browsers(1)
        .max_browsers(1)
        .idle_timeout(Duration::from_secs(1))
        .memory_ceiling_mb(16_384)
        .build()
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert!(eng.browsers().await.is_empty(), "the idle browser is still open");
    assert_eq!(warm.browsers().await.len(), 1, "min_browsers stay warm");
    eng.shutdown(Duration::from_secs(5)).await.unwrap();
    warm.shutdown(Duration::from_secs(5)).await.unwrap();
}

fn process_alive(pid: u32) -> bool {
    let pid = sysinfo::Pid::from_u32(pid);
    let mut sys = sysinfo::System::new().expect("sysinfo System");
    sys.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[pid]), true);
    sys.process(pid).is_some_and(|p| p.status() != sysinfo::ProcessStatus::Zombie)
}

/// Chrome does not outlive its engine: a browser still starting when shutdown() runs never
/// serves, and an engine dropped without shutdown() kills its browsers.
#[tokio::test(flavor = "multi_thread")]
async fn browsers_do_not_outlive_the_engine() {
    let eng = BrowserEngine::builder().max_browsers(1).memory_ceiling_mb(16_384).build().await.unwrap();
    let starting = tokio::spawn({
        let eng = eng.clone();
        async move { eng.acquire().await }
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    eng.shutdown(Duration::ZERO).await.unwrap();
    assert!(starting.await.unwrap().is_err(), "a lease was granted after shutdown()");
    assert!(eng.browsers().await.is_empty());

    let eng = BrowserEngine::builder()
        .min_browsers(1)
        .max_browsers(1)
        .memory_ceiling_mb(16_384)
        .build()
        .await
        .unwrap();
    let pid = eng.browsers().await[0].pid;
    drop(eng);
    let mut alive = true;
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        if !process_alive(pid) {
            alive = false;
            break;
        }
    }
    assert!(!alive, "Chrome {pid} outlived its dropped engine");
}

/// Text cut through an emoji reaches us as a lone UTF-16 surrogate. The whole message used to
/// be dropped, so the call waited out its timeout.
#[tokio::test(flavor = "multi_thread")]
async fn lone_surrogates_do_not_drop_messages() {
    let eng = engine(1, 1).await;
    let page = eng.acquire().await.unwrap();
    let start = std::time::Instant::now();
    let cut = page.evaluate("'\u{1F600}'.slice(1) + ' tail'").await.expect("the answer was dropped");
    assert_eq!(cut, json!("\u{FFFD} tail"));
    assert!(start.elapsed() < Duration::from_secs(5));
    page.close().await.unwrap();
    eng.shutdown(Duration::from_secs(5)).await.unwrap();
}

/// Text inside <script> is not page text. Matched on it, <body> was the element: a wait for text
/// not shown yet returned at once, and a click landed in the middle of the page.
#[tokio::test(flavor = "multi_thread")]
async fn text_selectors_ignore_script_contents() {
    let eng = BrowserEngine::builder()
        .max_browsers(1)
        .action_timeout(Duration::from_secs(1))
        .build()
        .await
        .unwrap();
    let page = eng.acquire().await.unwrap();
    page.goto("data:text/html,<body><p>Cart</p><script>window.__DATA__ = { label: 'Checkout' }</script></body>")
        .await
        .unwrap();
    assert!(page.get_by_text("checkout", false).wait().await.is_err(), "matched the script's text");
    assert_eq!(page.get_by_text("cart", false).text_content().await.unwrap().as_deref(), Some("Cart"));
    page.close().await.unwrap();
    eng.shutdown(Duration::from_secs(5)).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn connect_over_cdp_to_running_browser() {
    let chrome = benchmark_server::DebuggableChrome::start(&fluxwright::find_browser(true).unwrap()).await;
    let ws_url = chrome.ws_url.clone();

    // Connect over CDP using the remote endpoint constructor
    let remote_eng = BrowserEngine::connect_over_cdp(&ws_url)
        .await
        .expect("connected over CDP");
    let page = remote_eng.acquire().await.expect("acquired remote page lease");
    assert!(page.is_remote());
    assert_eq!(page.browser_pid(), 0);

    // Perform page actions
    page.goto("about:blank").await.unwrap();
    let title = page.title().await.unwrap();
    assert_eq!(title, "");

    let res = page.evaluate("10 * 4 + 2").await.unwrap();
    assert_eq!(res, json!(42));

    // Verify metrics show 0 local memory footprint
    let metrics = remote_eng.metrics().await;
    assert_eq!(metrics.browsers, 1);
    assert_eq!(metrics.browser_tree_rss_bytes, 0);

    // Also via the builder, and through the HTTP address that lists the WebSocket one
    let http_url = format!("http://{}", ws_url.trim_start_matches("ws://").split('/').next().unwrap());
    let remote_eng2 = BrowserEngine::builder()
        .connect_over_cdp(http_url)
        .max_contexts_per_browser(4)
        .build()
        .await
        .expect("builder connect_over_cdp");
    let page2 = remote_eng2.acquire().await.unwrap();
    assert!(page2.is_remote());
    drop(page2);

    drop(page);
    remote_eng2.shutdown(Duration::from_secs(5)).await.unwrap();
    remote_eng.shutdown(Duration::from_secs(5)).await.unwrap();
    drop(chrome);
}

#[tokio::test(flavor = "multi_thread")]
async fn connect_over_cdp_invalid_endpoint_fails_cleanly() {
    let err = BrowserEngine::connect_over_cdp("ws://127.0.0.1:1/invalid").await;
    assert!(err.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn alt_title_emulate_media_and_cookies() {
    let eng = engine(1, 1).await;
    let opts = fluxwright::JobOptions {
        emulation: fluxwright::Emulation {
            bypass_csp: true,
            ..Default::default()
        },
        ..Default::default()
    };
    let page = eng.acquire_job(&opts).await.unwrap();
    page.goto(
        "data:text/html,<style>@media print { p { color: rgb(255, 0, 0); } }</style>\
         <img alt='Site Logo' title='Hover Info'><p>T</p>",
    )
    .await
    .unwrap();
    assert_eq!(
        page.get_by_alt_text("Site Logo", true)
            .evaluate("(el) => el.tagName", None)
            .await
            .unwrap(),
        json!("IMG")
    );
    assert_eq!(
        page.get_by_title("hover", false)
            .evaluate("(el) => el.getAttribute('alt')", None)
            .await
            .unwrap(),
        json!("Site Logo")
    );
    page.emulate_media(Some("print"), Some("dark")).await.unwrap();
    assert_eq!(
        page.evaluate("getComputedStyle(document.querySelector('p')).color")
            .await
            .unwrap(),
        json!("rgb(255, 0, 0)")
    );
    assert_eq!(
        page.evaluate("matchMedia('(prefers-color-scheme: dark)').matches")
            .await
            .unwrap(),
        json!(true)
    );
    page.emulate_media(Some(""), Some("")).await.unwrap();
    page.goto("http://example.com").await.ok();
    page.add_cookies(&[fluxwright::Cookie {
        name: "a".into(),
        value: "1".into(),
        domain: "https://example.com".into(),
        path: String::new(),
        expires: -1.0,
        http_only: false,
        secure: false,
        same_site: "Lax".into(),
        partition_key: None,
        cross_site_ancestor: None,
    }])
    .await
    .unwrap();
    page.clear_cookies().await.unwrap();
    page.close().await.unwrap();
    eng.shutdown(Duration::from_secs(5)).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn rich_input_and_form_controls() {
    use fluxwright::{
        parse_modifiers, CheckOptions, ClickOptions, FileInput, FilePayload, HoverOptions,
        MouseButton, SelectEntry,
    };

    let eng = engine(1, 1).await;
    let mut opts = JobOptions::default();
    opts.emulation.has_touch = true;
    let page = eng.acquire_job(&opts).await.unwrap();
    let html = concat!(
        "<body style=\"margin:0;height:2000px\">",
        "<button id=\"btn\" style=\"border:0;padding:0;position:relative;width:80px;height:40px\" ",
        "oncontextmenu=\"event.preventDefault();window.__ctx=[event.button,event.shiftKey,Math.round(event.offsetX),Math.round(event.offsetY)]\" ",
        "ondblclick=\"window.__dbl=(window.__dbl||0)+1\" ",
        "onmouseenter=\"window.__hover=true\" ",
        "ontouchstart=\"window.__tap=(window.__tap||0)+1\">Btn</button>",
        "<div id=\"covered\" role=\"button\" aria-disabled=\"true\" onclick=\"window.__forced=true\" style=\"position:relative;width:40px;height:20px\">C</div>",
        "<div id=\"dragsrc\" style=\"position:absolute;left:120px;top:20px;width:20px;height:20px\" onmousedown=\"window.__dragStart=true\"></div>",
        "<div id=\"dragdst\" style=\"position:absolute;left:220px;top:20px;width:20px;height:20px\" onmouseup=\"window.__dragEnd=true\"></div>",
        "<input id=\"inp\" value=\"old\" onfocus=\"window.__foc=true\" onblur=\"window.__foc=false\" onkeydown=\"window.__keys=(window.__keys||[]);window.__keys.push(event.key)\">",
        "<iframe srcdoc='<input id=sub value=init>'></iframe>",
        "<input id=\"chk\" type=\"checkbox\"><input id=\"rad\" type=\"radio\" name=\"r\">",
        "<div id=\"sw\" role=\"switch\" tabindex=\"0\" aria-checked=\"false\" onclick=\"this.setAttribute('aria-checked',String(this.getAttribute('aria-checked')!=='true'))\">Sw</div>",
        "<select id=\"sel\" multiple><option value=\"a\">Alpha</option><option value=\"b\">Beta</option><option value=\"c\">Gamma</option></select>",
        "<input id=\"file\" type=\"file\" multiple>",
        "<div id=\"below\" style=\"margin-top:1400px\">End</div>",
        "<script>window.addEventListener('wheel',e=>{window.__wheel=e.deltaY;if(window.__resolveWheel)window.__resolveWheel(e.deltaY);},{passive:false});</script></body>",
    );
    page.goto(&format!("data:text/html,{html}")).await.unwrap();

    // Pointer options: trial, right-click + Shift + position, dblclick, hover, force.
    let shift = parse_modifiers(&["Shift".into()]).unwrap();
    page.click_with(
        "#btn",
        &ClickOptions {
            button: MouseButton::Right,
            click_count: 1,
            trial: true,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(page.evaluate("window.__ctx ?? null").await.unwrap(), json!(null));

    page.click_with(
        "#btn",
        &ClickOptions {
            button: MouseButton::Right,
            click_count: 1,
            position: Some((10.0, 12.0)),
            modifiers: shift,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(page.evaluate("window.__ctx").await.unwrap(), json!([2, true, 10, 12]));

    page.dblclick(
        "#btn",
        &ClickOptions {
            click_count: 2,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(page.evaluate("window.__dbl").await.unwrap(), json!(1));

    page.hover("#btn", &HoverOptions::default()).await.unwrap();
    assert_eq!(page.evaluate("window.__hover").await.unwrap(), json!(true));

    page.click_with(
        "#covered",
        &ClickOptions {
            click_count: 1,
            force: true,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(page.evaluate("window.__forced").await.unwrap(), json!(true));

    // Drag and scroll + mouse primitives.
    page.drag_and_drop("#dragsrc", "#dragdst", false).await.unwrap();
    assert_eq!(
        page.evaluate("[window.__dragStart, window.__dragEnd]").await.unwrap(),
        json!([true, true])
    );
    page.evaluate("window.__dragStart = false; window.__dragEnd = false;")
        .await
        .unwrap();
    page.locator("#dragsrc")
        .drag_to(&page.locator("#dragdst"))
        .await
        .unwrap();
    assert_eq!(
        page.evaluate("[window.__dragStart, window.__dragEnd]").await.unwrap(),
        json!([true, true])
    );

    page.scroll_into_view_if_needed("#below").await.unwrap();
    assert!(page.evaluate("window.scrollY").await.unwrap().as_f64().unwrap() > 500.0);
    page.evaluate("window.scrollTo(0, 0)").await.unwrap();
    page.mouse_move(10.0, 10.0, 2).await.unwrap();
    page.mouse_wheel(0.0, 120.0).await.unwrap();
    assert_eq!(
        page.evaluate(
            "window.__wheel ?? new Promise((res, rej) => { window.__resolveWheel = res; setTimeout(() => rej(new Error('wheel timeout')), 3000); })"
        )
        .await
        .unwrap(),
        json!(120)
    );

    // Focus/blur, keyboard chords, clear, press_sequentially, low-level keyboard, and iframe locator.
    page.focus("#inp").await.unwrap();
    assert_eq!(page.evaluate("window.__foc").await.unwrap(), json!(true));
    page.clear("#inp", false).await.unwrap();
    assert_eq!(page.evaluate("inp.value").await.unwrap(), json!(""));
    page.press_sequentially("#inp", "hello", None).await.unwrap();
    page.press("#inp", "ControlOrMeta+a", None).await.unwrap();
    page.press("#inp", "Backspace", None).await.unwrap();
    page.keyboard_down("Shift").await.unwrap();
    page.keyboard_press("KeyA", None).await.unwrap();
    page.keyboard_up("Shift").await.unwrap();
    page.keyboard_type("b", None).await.unwrap();
    page.keyboard_insert_text("世").await.unwrap();
    page.press("#inp", "Enter", None).await.unwrap();
    assert_eq!(page.evaluate("inp.value").await.unwrap(), json!("Ab世"));
    page.blur("#inp").await.unwrap();
    assert_eq!(page.evaluate("window.__foc").await.unwrap(), json!(false));

    let sub = page.frame_locator("iframe").locator("#sub");
    sub.clear(false).await.unwrap();
    sub.press_sequentially("in-iframe", None).await.unwrap();
    assert_eq!(
        sub.evaluate("el => el.value", None).await.unwrap(),
        json!("in-iframe")
    );

    // Forms: checkbox, switch role, radio uncheck error, select_option.
    page.check("#chk", &CheckOptions::default()).await.unwrap();
    assert_eq!(page.evaluate("chk.checked").await.unwrap(), json!(true));
    page.uncheck("#chk", &CheckOptions::default()).await.unwrap();
    assert_eq!(page.evaluate("chk.checked").await.unwrap(), json!(false));
    page.set_checked("#sw", true, &CheckOptions::default()).await.unwrap();
    assert_eq!(
        page.evaluate("sw.getAttribute('aria-checked')").await.unwrap(),
        json!("true")
    );
    assert!(page.locator("#rad").uncheck().await.is_err());

    let selected = page
        .select_option(
            "#sel",
            &[SelectEntry::Label("Beta".into()), SelectEntry::Index(2)],
            false,
        )
        .await
        .unwrap();
    assert_eq!(selected, vec!["b", "c"]);

    // Uploads: local path, clear, inline payloads, and filechooser listener.
    let tmp = std::env::temp_dir().join(format!("fluxwright-it-upload-{}.txt", std::process::id()));
    std::fs::write(&tmp, b"rust-upload").unwrap();
    page.set_input_files("#file", &FileInput::Paths(vec![tmp.clone()]))
        .await
        .unwrap();
    let _ = std::fs::remove_file(&tmp);
    assert!(page
        .evaluate("file.files[0]?.name")
        .await
        .unwrap()
        .as_str()
        .unwrap()
        .starts_with("fluxwright-it-upload-"));
    page.set_input_files("#file", &FileInput::Paths(Vec::new())).await.unwrap();
    assert_eq!(page.evaluate("file.files.length").await.unwrap(), json!(0));
    page.set_input_files(
        "#file",
        &FileInput::Payloads(vec![FilePayload {
            name: "mem.txt".into(),
            mime_type: "text/plain".into(),
            buffer: b"mem".to_vec(),
        }]),
    )
    .await
    .unwrap();
    assert_eq!(page.evaluate("file.files[0]?.name").await.unwrap(), json!("mem.txt"));

    let mut choosers = page.subscribe_file_choosers();
    let (click_res, fc) = tokio::join!(page.click("#file"), choosers.recv());
    click_res.unwrap();
    let fc = fc.expect("filechooser event");
    assert!(fc.is_multiple);
    fc.set_files(
        &FileInput::Payloads(vec![FilePayload {
            name: "chosen.txt".into(),
            mime_type: "text/plain".into(),
            buffer: b"ok".to_vec(),
        }]),
        Duration::from_secs(5),
    )
    .await
    .unwrap();
    assert_eq!(page.evaluate("file.files[0]?.name").await.unwrap(), json!("chosen.txt"));

    // Touch tap + raw touchscreen tap.
    page.tap("#btn", &HoverOptions::default()).await.unwrap();
    page.touchscreen_tap(15.0, 15.0).await.unwrap();
    assert_eq!(page.evaluate("window.__tap").await.unwrap(), json!(2));

    page.close().await.unwrap();
    eng.shutdown(Duration::from_secs(5)).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn locator_reading_filtering_and_strictness() {
    let eng = engine(1, 1).await;
    let page = eng.acquire_job(&JobOptions::default()).await.unwrap();
    page.goto(concat!(
        "data:text/html,",
        "<!doctype html><html><body>",
        "<h1>Top</h1>",
        "<h2 aria-level=\"2\">Sub Section</h2>",
        "<ul id=\"items\">",
        "<li class=\"row\"><b>Apple</b> <span class=\"tag\">fresh</span></li>",
        "<li class=\"row\"><span class=\"name\">Banana</span> <span class=\"tag\">ripe</span></li>",
        "<li class=\"row\" style=\"display:none\">HiddenFruit</li>",
        "</ul>",
        "<input id=\"ro\" readonly value=\"locked\" data-kind=\"text\">",
        "<input id=\"ed\" value=\"hello\">",
        "<input id=\"dis\" disabled value=\"nope\">",
        "<input id=\"cb\" type=\"checkbox\" checked>",
        "<div id=\"ce\" contenteditable=\"true\">Edit <em>me</em></div>",
        "<button id=\"tog\" aria-pressed=\"true\" aria-expanded=\"false\">Toggle</button>",
        "<button id=\"disbtn\" aria-disabled=\"true\">Blocked</button>",
        "<button id=\"hidbtn\" style=\"display:none\">Secret</button>",
        "<div role=\"tab\" aria-selected=\"true\">SelectedTab</div>",
        "<div role=\"tab\" aria-selected=\"false\">OtherTab</div>",
        "<div id=\"parent\"><span id=\"child\">Leaf</span></div>",
        "<span class=\"multi\">One</span><span class=\"multi\">Two</span>",
        "</body></html>",
    ))
    .await
    .unwrap();

    // Bulk & list methods never throw strict-mode errors.
    let items = page.locator("#items li");
    assert_eq!(items.count().await.unwrap(), 3);
    assert_eq!(items.all().await.unwrap().len(), 3);
    assert_eq!(
        items.all_text_contents().await.unwrap(),
        vec!["Apple fresh", "Banana ripe", "HiddenFruit"]
    );
    assert_eq!(items.all_inner_texts().await.unwrap().len(), 3);

    // Non-existent iframe / elements degrade to empty without waiting.
    assert_eq!(page.frame_locator("#missing-iframe").locator("div").count().await.unwrap(), 0);
    assert!(page.locator("#does-not-exist").is_hidden().await.unwrap());
    assert!(!page.locator("#does-not-exist").is_visible().await.unwrap());

    // Readers & immediate predicates on single matches.
    assert_eq!(items.first().inner_text().await.unwrap(), "Apple fresh");
    assert_eq!(items.first().inner_html().await.unwrap(), "<b>Apple</b> <span class=\"tag\">fresh</span>");
    assert_eq!(page.locator("#ed").input_value().await.unwrap(), "hello");
    assert_eq!(page.locator("#ro").get_attribute("data-kind").await.unwrap().as_deref(), Some("text"));
    assert_eq!(page.locator("#ro").get_attribute("data-missing").await.unwrap(), None);

    assert!(page.locator("#ed").is_visible().await.unwrap());
    assert!(page.locator("#hidbtn").is_hidden().await.unwrap());
    assert!(page.locator("#ed").is_enabled().await.unwrap());
    assert!(page.locator("#dis").is_disabled().await.unwrap());
    assert!(page.locator("#disbtn").is_disabled().await.unwrap());
    assert!(page.locator("#cb").is_checked().await.unwrap());
    assert!(page.locator("#ed").is_editable().await.unwrap());
    assert!(!page.locator("#ro").is_editable().await.unwrap());
    assert!(!page.locator("#dis").is_editable().await.unwrap());
    assert!(page.locator("#ce").is_editable().await.unwrap());

    // Strict mode: Page shortcuts pick first; Locator rejects multiple matches cleanly (including is_visible).
    assert_eq!(page.inner_text(".multi").await.unwrap(), "One");
    let strict_err = page.locator(".multi").inner_text().await.unwrap_err().to_string();
    assert!(strict_err.contains("strict mode violation"), "got {strict_err}");
    let vis_err = page.locator(".multi").is_visible().await.unwrap_err().to_string();
    assert!(vis_err.contains("strict mode violation"), "got {vis_err}");

    // Filters (has, has_not, has_not_text, regex) & combinators (and, or).
    let with_b = items.filter_has(&page.locator("b"));
    assert_eq!(with_b.inner_text().await.unwrap(), "Apple fresh");
    let without_b = items.filter_has_not(&page.locator("b")).filter_has_not_text("Hidden");
    assert_eq!(without_b.inner_text().await.unwrap(), "Banana ripe");
    let re_match = items.filter_has_text_regex("^Ban", "");
    assert_eq!(re_match.inner_text().await.unwrap(), "Banana ripe");
    let and_match = page.locator("input").and(&page.locator("#ed"));
    assert_eq!(and_match.input_value().await.unwrap(), "hello");
    let or_match = page.locator("#cb").or(&page.locator("#ed"));
    assert_eq!(or_match.count().await.unwrap(), 2);

    // XPath + parent `..`.
    assert_eq!(page.locator("//button[@id='tog']").inner_text().await.unwrap(), "Toggle");
    assert_eq!(page.locator("xpath=//div[@id='ce']/em").inner_text().await.unwrap(), "me");
    assert_eq!(page.locator("#child").locator("..").get_attribute("id").await.unwrap().as_deref(), Some("parent"));

    // Extended getByRole options + regex name.
    let h2 = page.get_by_role_with(
        "heading",
        &fluxwright::RoleOptions { level: Some(2), name_regex: Some(("^Sub".into(), "".into())), ..Default::default() },
    );
    assert_eq!(h2.inner_text().await.unwrap(), "Sub Section");
    assert_eq!(
        page.get_by_role_with(
            "button",
            &fluxwright::RoleOptions { pressed: Some(true), expanded: Some(false), ..Default::default() }
        )
        .get_attribute("id")
        .await
        .unwrap()
        .as_deref(),
        Some("tog")
    );
    assert_eq!(
        page.get_by_role_with(
            "button",
            &fluxwright::RoleOptions { disabled: Some(true), ..Default::default() }
        )
        .inner_text()
        .await
        .unwrap(),
        "Blocked"
    );
    assert_eq!(
        page.get_by_role_with(
            "button",
            &fluxwright::RoleOptions { name: Some("Secret".into()), include_hidden: true, ..Default::default() }
        )
        .get_attribute("id")
        .await
        .unwrap()
        .as_deref(),
        Some("hidbtn")
    );
    assert_eq!(
        page.get_by_role_with(
            "checkbox",
            &fluxwright::RoleOptions { checked: Some(true), ..Default::default() }
        )
        .get_attribute("id")
        .await
        .unwrap()
        .as_deref(),
        Some("cb")
    );
    assert_eq!(
        page.get_by_role_with(
            "tab",
            &fluxwright::RoleOptions { selected: Some(true), ..Default::default() }
        )
        .inner_text()
        .await
        .unwrap(),
        "SelectedTab"
    );

    page.close().await.unwrap();
    eng.shutdown(Duration::from_secs(5)).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn navigation_and_wait_helpers() {
    use std::sync::atomic::AtomicUsize;

    let hits = Arc::new(AtomicUsize::new(0));
    let hits_a = Arc::clone(&hits);
    let app = axum::Router::new()
        .route(
            "/a",
            axum::routing::get(move || {
                let n = hits_a.fetch_add(1, Ordering::SeqCst) + 1;
                async move { axum::response::Html(format!("<title>A-{n}</title><h1 id='h'>A</h1>")) }
            }),
        )
        .route(
            "/redir",
            axum::routing::get(|| async { axum::response::Redirect::temporary("/b") }),
        )
        .route(
            "/b",
            axum::routing::get(|| async { axum::response::Html("<title>B</title><div id='b'>B</div>") }),
        )
        .route(
            "/slow",
            axum::routing::get(|| async {
                tokio::time::sleep(Duration::from_millis(250)).await;
                "slow-ok"
            }),
        )
        .route(
            "/delayed-nav",
            axum::routing::get(|| async {
                axum::response::Html(
                    "<script>setTimeout(() => { location.href = '/done'; }, 100);</script>",
                )
            }),
        )
        .route(
            "/done",
            axum::routing::get(|| async { axum::response::Html("<title>Done</title>") }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let base = format!("http://{addr}");

    let eng = engine(1, 1).await;
    let page = eng.acquire_job(&JobOptions::default()).await.unwrap();
    assert_eq!(page.url(), "about:blank");

    // Empty history returns false cleanly.
    assert!(!page.go_back().await.unwrap());
    assert!(!page.go_forward().await.unwrap());

    // Navigation, redirect URL tracking, reload, and history traversal.
    page.goto(&format!("{base}/a")).await.unwrap();
    assert_eq!(page.url(), format!("{base}/a"));
    assert_eq!(page.title().await.unwrap(), "A-1");

    page.reload().await.unwrap();
    assert_eq!(page.title().await.unwrap(), "A-2");

    page.goto(&format!("{base}/redir")).await.unwrap();
    assert_eq!(page.url(), format!("{base}/b"));
    assert_eq!(page.title().await.unwrap(), "B");

    assert!(page.go_back().await.unwrap());
    assert_eq!(page.url(), format!("{base}/a"));
    assert!(page.go_forward().await.unwrap());
    assert_eq!(page.url(), format!("{base}/b"));
    assert!(!page.go_forward().await.unwrap());

    // Same-document history (pushState).
    page.evaluate("history.pushState({}, '', '/b#sec')").await.unwrap();
    assert_eq!(page.url(), format!("{base}/b#sec"));
    assert!(page.go_back().await.unwrap());
    assert_eq!(page.url(), format!("{base}/b"));
    assert!(page.go_forward().await.unwrap());
    assert_eq!(page.url(), format!("{base}/b#sec"));

    // set_content writes DOM and runs inline scripts.
    page.set_content("<h1 id='sc'>Written</h1><script>window.__sc = 7</script>")
        .await
        .unwrap();
    assert_eq!(page.inner_text("#sc").await.unwrap(), "Written");
    assert_eq!(page.evaluate("window.__sc").await.unwrap(), json!(7));

    // wait_for_load_state: already loaded + networkidle waiting on in-flight fetch.
    page.goto(&format!("{base}/a")).await.unwrap();
    page.wait_for_load_state(WaitUntil::Load).await.unwrap();
    page.wait_for_load_state(WaitUntil::NetworkIdle).await.unwrap();
    page.evaluate("window.__slowDone = false; fetch('/slow').then(() => { window.__slowDone = true; })")
        .await
        .unwrap();
    page.wait_for_load_state(WaitUntil::NetworkIdle).await.unwrap();
    assert_eq!(page.evaluate("window.__slowDone").await.unwrap(), json!(true));

    // wait_for_url across delayed client redirect + timeout.
    page.goto(&format!("{base}/delayed-nav")).await.unwrap();
    page.wait_for_url("**/done", WaitUntil::Load).await.unwrap();
    assert_eq!(page.url(), format!("{base}/done"));
    page.set_default_timeout(Duration::from_millis(400));
    page.set_default_navigation_timeout(Duration::from_millis(400));
    assert!(page.wait_for_url("**/never-matches", WaitUntil::Load).await.unwrap_err().is_timeout());

    // wait_for_function: delayed truthy value, numeric interval, DOM node, JS throw, and timeout.
    page.set_default_timeout(Duration::from_secs(5));
    page.evaluate("setTimeout(() => { window.__ready = 42; }, 80)").await.unwrap();
    assert_eq!(
        page.wait_for_function("window.__ready && { v: window.__ready }")
            .await
            .unwrap(),
        json!({ "v": 42 })
    );
    page.evaluate("setTimeout(() => { const d = document.createElement('span'); d.id = 'late'; document.body.append(d); }, 60)")
        .await
        .unwrap();
    assert!(!page
        .wait_for_function_with("document.querySelector('#late')", fluxwright::WaitPolling::Interval(Duration::from_millis(25)))
        .await
        .unwrap()
        .is_null());
    let js_err = page
        .wait_for_function("(() => { throw new Error('wait-boom') })()")
        .await
        .unwrap_err()
        .to_string();
    assert!(js_err.contains("wait-boom"), "got {js_err}");
    page.set_default_timeout(Duration::from_millis(300));
    assert!(page.wait_for_function("false").await.unwrap_err().is_timeout());

    page.close().await.unwrap();
    eng.shutdown(Duration::from_secs(5)).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn init_scripts_bindings_and_tags() {
    let app = axum::Router::new()
        .route(
            "/page",
            axum::routing::get(|| async {
                axum::response::Html(concat!(
                    "<!doctype html><html><body>",
                    "<p id='out'></p><p id='styled'>StyleMe</p>",
                    "<iframe id='sub' src='/child'></iframe>",
                    "<script>document.getElementById('out').textContent = String(window.__early);</script>",
                    "</body></html>",
                ))
            }),
        )
        .route(
            "/child",
            axum::routing::get(|| async {
                axum::response::Html("<span id='c'></span><script>window.__childEarly = window.__early;</script>")
            }),
        )
        .route(
            "/ext.js",
            axum::routing::get(|| async {
                (
                    [(axum::http::header::CONTENT_TYPE, "application/javascript")],
                    "window.__fromUrl = 'ext-ok';",
                )
            }),
        )
        .route(
            "/ext.css",
            axum::routing::get(|| async {
                ([(axum::http::header::CONTENT_TYPE, "text/css")], "#styled { margin-left: 24px; }")
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let base = format!("http://{addr}");

    let eng = engine(1, 1).await;
    let page = eng.acquire_job(&JobOptions::default()).await.unwrap();

    // 1. add_init_script runs before inline page script, survives reload, and runs inside iframes.
    page.add_init_script("window.__early = (window.__early || 0) + 41;")
        .await
        .unwrap();
    page.goto(&format!("{base}/page")).await.unwrap();
    assert_eq!(page.inner_text("#out").await.unwrap(), "41");
    assert_eq!(
        page.evaluate("document.getElementById('sub').contentWindow.__childEarly")
            .await
            .unwrap(),
        json!(41)
    );
    page.reload().await.unwrap();
    assert_eq!(page.inner_text("#out").await.unwrap(), "41");

    // 2. expose_function works immediately, across reload, from iframes, propagates errors, and rejects duplicates.
    page.expose_function("hostAdd", |args| async move {
        let a = args.first().and_then(|v| v.as_i64()).unwrap_or(0);
        let b = args.get(1).and_then(|v| v.as_i64()).unwrap_or(0);
        Ok(json!(a + b))
    })
    .await
    .unwrap();
    assert_eq!(page.evaluate("hostAdd(19, 23)").await.unwrap(), json!(42));
    assert_eq!(
        page.evaluate("document.getElementById('sub').contentWindow.hostAdd(5, 6)")
            .await
            .unwrap(),
        json!(11)
    );
    page.reload().await.unwrap();
    assert_eq!(page.evaluate("hostAdd(10, 5)").await.unwrap(), json!(15));

    let dup = page
        .expose_function("hostAdd", |_| async { Ok(json!(0)) })
        .await
        .unwrap_err()
        .to_string();
    assert!(dup.contains("already registered"), "got {dup}");

    page.expose_function("hostFail", |_| async { Err("boom-from-rust".into()) })
        .await
        .unwrap();
    let err = page
        .evaluate("hostFail()")
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("boom-from-rust"), "got {err}");

    // 3. add_script_tag & add_style_tag: content, url, path, and missing URL rejection.
    page.add_script_tag(&fluxwright::ScriptTagOptions {
        content: Some("window.__inlineTag = 77;".into()),
        ..Default::default()
    })
    .await
    .unwrap();
    assert_eq!(page.evaluate("window.__inlineTag").await.unwrap(), json!(77));

    page.add_script_tag(&fluxwright::ScriptTagOptions {
        url: Some(format!("{base}/ext.js")),
        ..Default::default()
    })
    .await
    .unwrap();
    assert_eq!(page.evaluate("window.__fromUrl").await.unwrap(), json!("ext-ok"));

    let dir = std::env::temp_dir();
    let js_path = dir.join(format!("fluxwright-it-{}.js", std::process::id()));
    let css_path = dir.join(format!("fluxwright-it-{}.css", std::process::id()));
    std::fs::write(&js_path, "window.__fromFile = 'file-ok';").unwrap();
    std::fs::write(&css_path, "#styled { padding-top: 13px; }").unwrap();
    page.add_script_tag_path(&js_path, None).await.unwrap();
    page.add_style_tag_path(&css_path).await.unwrap();
    let _ = std::fs::remove_file(&js_path);
    let _ = std::fs::remove_file(&css_path);
    assert_eq!(page.evaluate("window.__fromFile").await.unwrap(), json!("file-ok"));
    assert_eq!(
        page.evaluate("getComputedStyle(document.getElementById('styled')).paddingTop")
            .await
            .unwrap(),
        json!("13px")
    );

    assert!(page
        .add_script_tag(&fluxwright::ScriptTagOptions {
            url: Some(format!("{base}/missing.js")),
            ..Default::default()
        })
        .await
        .is_err());

    page.add_style_tag(&fluxwright::StyleTagOptions {
        content: Some("#styled { color: rgb(255, 0, 0); }".into()),
        url: None,
    })
    .await
    .unwrap();
    page.add_style_tag(&fluxwright::StyleTagOptions {
        url: Some(format!("{base}/ext.css")),
        content: None,
    })
    .await
    .unwrap();
    assert_eq!(
        page.evaluate("getComputedStyle(document.getElementById('styled')).color")
            .await
            .unwrap(),
        json!("rgb(255, 0, 0)")
    );
    assert_eq!(
        page.evaluate("getComputedStyle(document.getElementById('styled')).marginLeft")
            .await
            .unwrap(),
        json!("24px")
    );

    page.close().await.unwrap();
    eng.shutdown(Duration::from_secs(5)).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn multi_tab_popups_and_frames() {
    use axum::{http::header, response::Html, routing::get, Router};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = Router::new()
        .route(
            "/set-cookie",
            get(|| async {
                ([(header::SET_COOKIE, "shared=1; Path=/")], Html("<title>CookieSet</title>"))
            }),
        )
        .route(
            "/check-cookie",
            get(|headers: axum::http::HeaderMap| async move {
                headers
                    .get(header::COOKIE)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_string()
            }),
        )
        .route("/api", get(|| async { "real" }))
        .route(
            "/opener",
            get(|| async {
                Html(
                    r#"<!doctype html><title>Opener</title>
                    <button id="open-btn" onclick="window.open('/popup', '_blank')">Open</button>
                    <a id="blank-link" href="/popup2" target="_blank">Link</a>"#,
                )
            }),
        )
        .route(
            "/popup",
            get(|| async { Html("<title>Popup1</title><p id='p'>from-popup</p>") }),
        )
        .route(
            "/popup2",
            get(|| async { Html("<title>Popup2</title><p id='p2'>link-popup</p>") }),
        )
        .route(
            "/frames-host",
            get(move || async move {
                Html(format!(
                    r#"<!doctype html><title>Host</title>
                    <iframe id="same" name="same-fr" src="http://127.0.0.1:{port}/same-child"></iframe>
                    <iframe id="cross" name="cross-fr" src="http://localhost:{port}/cross-child"></iframe>"#
                ))
            }),
        )
        .route(
            "/same-child",
            get(|| async {
                Html(
                    r#"<!doctype html><title>SameTitle</title>
                    <button id="sb" onclick="this.textContent='clicked-same'">SameBtn</button>"#,
                )
            }),
        )
        .route(
            "/same-next",
            get(|| async { Html("<p id='sn'>navigated-same</p>") }),
        )
        .route(
            "/cross-child",
            get(|| async {
                Html(
                    r#"<!doctype html><title>CrossTitle</title>
                    <button id="cb" onclick="this.dataset.n = (+this.dataset.n || 0) + 1; this.textContent='clicked-cross'">CrossBtn</button>"#,
                )
            }),
        );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let base = format!("http://127.0.0.1:{port}");

    let eng = engine(1, 2).await;
    let mut opts = JobOptions::default().locale("fr-FR");
    opts.base_url = Some(base.clone());
    let ctx = eng.acquire_context_with(&opts).await.unwrap();

    // Context-wide init script and exposed function reach all tabs and popups.
    ctx.add_init_script("window.__ctxInit = 'shared-init';")
        .await
        .unwrap();
    ctx.expose_function("ctxMul", |args| async move {
        let a = args.first().and_then(|v| v.as_i64()).unwrap_or(0);
        let b = args.get(1).and_then(|v| v.as_i64()).unwrap_or(0);
        Ok(json!(a * b))
    })
    .await
    .unwrap();

    // 1. Multi-tab context: shared cookies, independent per-page routes & dialogs.
    let tab1 = ctx.new_page().await.unwrap();
    let tab2 = ctx.new_page().await.unwrap();
    tab1.goto("/set-cookie").await.unwrap();
    tab2.goto("/check-cookie").await.unwrap();
    let cookie_body = tab2.inner_text("body").await.unwrap();
    assert!(cookie_body.contains("shared=1"), "{cookie_body}");
    assert_eq!(tab2.evaluate("ctxMul(6, 7)").await.unwrap(), json!(42));

    let mut r1 = tab1.intercept().await.unwrap();
    tokio::spawn(async move {
        while let Some(req) = r1.recv().await {
            if req.url.ends_with("/api") {
                let _ = req
                    .fulfill(fluxwright::Fulfill {
                        body: b"from-tab1".to_vec(),
                        ..Default::default()
                    })
                    .await;
            } else {
                let _ = req.continue_with(fluxwright::Overrides::default()).await;
            }
        }
    });
    assert_eq!(
        tab1.evaluate("fetch('/api').then(r => r.text())").await.unwrap(),
        json!("from-tab1")
    );
    assert_eq!(
        tab2.evaluate("fetch('/api').then(r => r.text())").await.unwrap(),
        json!("real")
    );
    tab1.bring_to_front().await.unwrap();
    tab1.close().await.unwrap();
    assert!(!tab2.is_closed());
    assert_eq!(tab2.evaluate("window.__ctxInit").await.unwrap(), json!("shared-init"));

    // 2. Popup capture via window.open and target=_blank, preserving opener_target_id.
    let mut popups = tab2.subscribe_popups();
    tab2.goto("/opener").await.unwrap();
    tab2.locator("#open-btn").click().await.unwrap();
    let pop1 = tokio::time::timeout(Duration::from_secs(10), popups.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(pop1.opener_target_id(), Some(tab2.target_id()));
    for _ in 0..50 {
        if pop1.url().ends_with("/popup") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(pop1.inner_text("#p").await.unwrap(), "from-popup");
    assert_eq!(pop1.evaluate("window.__ctxInit").await.unwrap(), json!("shared-init"));
    assert_eq!(
        pop1.evaluate("(async () => [navigator.language, await ctxMul(3, 5)])()")
            .await
            .unwrap(),
        json!(["fr-FR", 15])
    );
    pop1.close().await.unwrap();
    assert!(!tab2.is_closed());

    tab2.locator("#blank-link").click().await.unwrap();
    let pop2 = tokio::time::timeout(Duration::from_secs(10), popups.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(pop2.inner_text("#p2").await.unwrap(), "link-popup");
    pop2.close().await.unwrap();

    // 3. Imperative Frame API for same-origin and cross-origin OOPIF iframes.
    tab2.goto("/frames-host").await.unwrap();
    let mut found = None;
    for _ in 0..100 {
        let frames = tab2.frames();
        if frames.iter().any(|f| f.name() == "same-fr" && f.url().ends_with("/same-child"))
            && frames.iter().any(|f| f.name() == "cross-fr" && f.url().ends_with("/cross-child"))
        {
            found = Some((frames.len(), tab2.main_frame().id().to_string()));
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    let (count, main_id) = found.expect("frames loaded");
    assert_eq!(count, 3);
    assert_eq!(tab2.main_frame().child_frames().len(), 2);

    let frames = tab2.frames();
    let same = frames.iter().find(|f| f.name() == "same-fr").unwrap();
    let cross = frames.iter().find(|f| f.name() == "cross-fr").unwrap();
    assert_eq!(same.parent_frame().unwrap().id(), main_id);
    assert_eq!(cross.parent_frame().unwrap().id(), main_id);
    assert!(!same.is_detached());
    assert!(!cross.is_detached());

    same.locator("#sb").click().await.unwrap();
    assert_eq!(same.locator("#sb").inner_text().await.unwrap(), "clicked-same");
    assert_eq!(same.title().await.unwrap(), "SameTitle");

    cross.locator("#cb").click().await.unwrap();
    assert_eq!(cross.locator("#cb").inner_text().await.unwrap(), "clicked-cross");
    // The cross-site click is re-sent only when no press reached the frame: never twice.
    assert_eq!(cross.locator("#cb").get_attribute("data-n").await.unwrap().as_deref(), Some("1"));
    assert_eq!(cross.title().await.unwrap(), "CrossTitle");

    same.goto(&format!("{base}/same-next")).await.unwrap();
    assert_eq!(same.locator("#sn").inner_text().await.unwrap(), "navigated-same");

    tab2.evaluate("document.getElementById('same').remove()").await.unwrap();
    for _ in 0..50 {
        if same.is_detached() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(same.is_detached());

    ctx.close().await.unwrap();
    assert!(tab2.is_closed());
    eng.shutdown(Duration::from_secs(5)).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn cdp_session_send_events_and_oopif() {
    use axum::{response::Html, routing::get, Router};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = Router::new()
        .route(
            "/host",
            get(move || async move {
                Html(format!(
                    r#"<!doctype html><title>CdpHost</title>
                    <iframe id="same" name="same-fr" src="http://127.0.0.1:{port}/same"></iframe>
                    <iframe id="cross" name="cross-fr" src="http://localhost:{port}/cross"></iframe>"#
                ))
            }),
        )
        .route("/same", get(|| async { Html("<p id='s'>same</p>") }))
        .route("/cross", get(|| async { Html("<p id='c'>cross</p>") }));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let base = format!("http://127.0.0.1:{port}");

    let eng = BrowserEngine::builder()
        .max_browsers(1)
        .max_contexts_per_browser(2)
        .memory_ceiling_mb(16_384)
        .queue_capacity(64)
        .acquire_timeout(Duration::from_secs(60))
        .args(["--site-per-process"])
        .build()
        .await
        .expect("engine");
    let mut opts = JobOptions::default();
    opts.base_url = Some(base);
    let ctx = eng.acquire_context_with(&opts).await.unwrap();
    let other_ctx = eng.acquire_context().await.unwrap();
    let page = ctx.new_page().await.unwrap();

    // Wrong context rejects.
    let wrong = other_ctx.new_cdp_session(&page).await;
    assert!(wrong.is_err());

    let cdp = ctx.new_cdp_session(&page).await.unwrap();
    let mut events = cdp.subscribe_events();
    cdp.send("Runtime.enable", json!({}), Duration::from_secs(5))
        .await
        .unwrap();
    let eval = cdp
        .send(
            "Runtime.evaluate",
            json!({ "expression": "console.log('cdp-hi', 42); 6 * 7", "returnByValue": true }),
            Duration::from_secs(5),
        )
        .await
        .unwrap();
    assert_eq!(eval["result"]["value"], json!(42));

    let saw_console = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(ev) = events.recv().await {
            if ev.method == "Runtime.consoleAPICalled"
                && ev.params["args"][0]["value"] == json!("cdp-hi")
            {
                return true;
            }
        }
        false
    })
    .await
    .unwrap();
    assert!(saw_console, "expected Runtime.consoleAPICalled event");

    cdp.detach(Duration::from_secs(5)).await.unwrap();
    assert!(cdp.is_detached());
    assert!(cdp
        .send("Runtime.evaluate", json!({ "expression": "1" }), Duration::from_secs(5))
        .await
        .is_err());
    // Page itself remains healthy after session detach.
    assert_eq!(page.evaluate("10 + 5").await.unwrap(), json!(15));

    // OOPIF vs same-origin frame CDPSession.
    page.goto("/host").await.unwrap();
    let mut loaded = false;
    for _ in 0..100 {
        let fs = page.frames();
        if fs.iter().any(|f| f.name() == "same-fr" && f.url().ends_with("/same"))
            && fs.iter().any(|f| f.name() == "cross-fr" && f.url().ends_with("/cross"))
        {
            loaded = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    assert!(loaded, "frames did not load");

    let frames = page.frames();
    let same = frames.iter().find(|f| f.name() == "same-fr").unwrap();
    let cross = frames.iter().find(|f| f.name() == "cross-fr").unwrap();
    let err = same.new_cdp_session().await.err().expect("same-origin frame should reject");
    assert!(err.to_string().contains("separate CDP session"), "{err}");

    let cross_cdp = cross.new_cdp_session().await.unwrap();
    let cross_res = cross_cdp
        .send(
            "Runtime.evaluate",
            json!({ "expression": "document.getElementById('c').textContent", "returnByValue": true }),
            Duration::from_secs(5),
        )
        .await
        .unwrap();
    assert_eq!(cross_res["result"]["value"], json!("cross"));
    cross_cdp.detach(Duration::from_secs(5)).await.unwrap();

    other_ctx.close().await.unwrap();
    ctx.close().await.unwrap();
    eng.shutdown(Duration::from_secs(5)).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn api_request_cookies_and_indexeddb() {
    use std::collections::HashMap;
    use axum::{
        extract::Query,
        http::{header, HeaderMap, StatusCode},
        response::{Html, IntoResponse, Redirect},
        routing::{get, post},
        Json, Router,
    };
    use fluxwright::{ApiRequestOptions, Cookie, CookieFilter, Fulfill, RouteFetchOptions};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = Router::new()
        .route("/idb", get(|| async { Html("<p id='ready'>ok</p>") }))
        .route("/app/sub", get(|| async { Html("<p>app</p>") }))
        .route("/apple", get(|| async { Html("<p>apple</p>") }))
        .route(
            "/api/login",
            post(|headers: HeaderMap, body: String| async move {
                let extra = headers
                    .get("x-ctx")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_string();
                let mut out_headers = HeaderMap::new();
                out_headers.append(
                    header::SET_COOKIE,
                    "api_tok=secret99; Path=/; HttpOnly".parse().unwrap(),
                );
                out_headers.append(
                    header::SET_COOKIE,
                    "vis=yes; Path=/".parse().unwrap(),
                );
                (out_headers, Json(json!({ "body": body, "xCtx": extra })))
            }),
        )
        .route(
            "/api/echo",
            get(|Query(q): Query<HashMap<String, String>>, headers: HeaderMap| async move {
                let cookie = headers
                    .get("cookie")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_string();
                let extra = headers
                    .get("x-ctx")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_string();
                Json(json!({ "cookie": cookie, "xCtx": extra, "q": q }))
            }),
        )
        .route("/api/redir", get(|| async { Redirect::temporary("/api/echo") }))
        .route(
            "/api/fail",
            get(|| async { (StatusCode::NOT_FOUND, "missing").into_response() }),
        )
        .route(
            "/api/data",
            get(|| async { Json(json!({ "items": ["real"] })) }),
        );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let base = format!("http://127.0.0.1:{port}");

    let eng = engine(1, 2).await;
    let mut opts = JobOptions::default();
    opts.emulation
        .extra_http_headers
        .push(("X-Ctx".into(), "from-ctx".into()));
    opts.base_url = Some(base.clone());
    let ctx = eng.acquire_context_with(&opts).await.unwrap();

    // 1. Cookies URL filtering & selective clearCookies.
    let mk = |name: &str, path: &str, domain: &str| Cookie {
        name: name.into(),
        value: format!("{name}-v"),
        domain: domain.into(),
        path: path.into(),
        expires: -1.0,
        http_only: false,
        secure: false,
        same_site: "Lax".into(),
        partition_key: None,
        cross_site_ancestor: None,
    };
    ctx.add_cookies(&[
        mk("root_c", "/", "127.0.0.1"),
        mk("app_c", "/app", "127.0.0.1"),
        mk("loc_c", "/", "localhost"),
    ])
    .await
    .unwrap();
    let app_cookies = ctx
        .cookies_for_urls(&[format!("{base}/app/sub")])
        .await
        .unwrap();
    let mut app_names: Vec<_> = app_cookies.iter().map(|c| c.name.as_str()).collect();
    app_names.sort();
    assert_eq!(app_names, vec!["app_c", "root_c"]);

    let apple_cookies = ctx
        .cookies_for_urls(&[format!("{base}/apple")])
        .await
        .unwrap();
    assert_eq!(
        apple_cookies.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
        vec!["root_c"]
    );

    ctx.clear_cookies_filtered(&CookieFilter {
        name: Some("app_c".into()),
        ..Default::default()
    })
    .await
    .unwrap();
    ctx.clear_cookies_filtered(&CookieFilter {
        domain: Some("localhost".into()),
        ..Default::default()
    })
    .await
    .unwrap();
    let rem = ctx.cookies().await.unwrap();
    assert_eq!(
        rem.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
        vec!["root_c"]
    );
    ctx.clear_cookies().await.unwrap();

    // 2. IndexedDB storageState capture + zero-race restore.
    let page = ctx.new_page().await.unwrap();
    page.goto("/idb").await.unwrap();
    page.evaluate(
        r#"(async () => {
            localStorage.setItem('lsKey', 'lsVal');
            await new Promise((resolve, reject) => {
                const req = indexedDB.open('authDb', 2);
                req.onupgradeneeded = () => {
                    const db = req.result;
                    const tokens = db.createObjectStore('tokens', { keyPath: 'id' });
                    tokens.createIndex('byRole', 'role', { unique: false });
                    db.createObjectStore('kv');
                };
                req.onsuccess = () => {
                    const db = req.result;
                    const tx = db.transaction(['tokens', 'kv'], 'readwrite');
                    tx.objectStore('tokens').put({ id: 'u1', role: 'admin', token: 'tok-123' });
                    tx.objectStore('kv').put({ when: new Date('2026-01-02T03:04:05.000Z') }, 'stamp');
                    tx.oncomplete = () => { db.close(); resolve(true); };
                    tx.onerror = () => reject(tx.error);
                };
                req.onerror = () => reject(req.error);
            });
        })()"#,
    )
    .await
    .unwrap();
    let idb_state = page.storage_state_with(true).await.unwrap();
    assert!(
        idb_state
            .origins
            .iter()
            .any(|o| o.indexed_db.as_ref().is_some_and(|dbs| dbs.iter().any(|d| d.name == "authDb"))),
        "expected authDb in storageState: {idb_state:?}"
    );

    let restored_ctx = eng
        .acquire_context_with(&JobOptions::default().storage_state(idb_state))
        .await
        .unwrap();
    let restored_page = restored_ctx.new_page().await.unwrap();
    restored_page.goto(&format!("{base}/idb")).await.unwrap();
    let restored = restored_page
        .evaluate(
            r#"(async () => {
                return await new Promise((resolve, reject) => {
                    const req = indexedDB.open('authDb', 2);
                    req.onsuccess = () => {
                        try {
                            const db = req.result;
                            const tx = db.transaction(['tokens', 'kv'], 'readonly');
                            const tokStore = tx.objectStore('tokens');
                            const idx = Array.from(tokStore.indexNames);
                            const r1 = tokStore.get('u1');
                            const r2 = tx.objectStore('kv').get('stamp');
                            tx.oncomplete = () => {
                                try {
                                    const out = {
                                        ls: localStorage.getItem('lsKey'),
                                        token: r1.result && r1.result.token,
                                        hasDate: r2.result && (r2.result.when instanceof Date) && r2.result.when.toISOString(),
                                        idx,
                                    };
                                    db.close();
                                    resolve(out);
                                } catch (e) {
                                    reject(e);
                                }
                            };
                            tx.onerror = () => reject(tx.error);
                        } catch (e) {
                            reject(e);
                        }
                    };
                    req.onerror = () => reject(req.error);
                });
            })()"#,
        )
        .await
        .unwrap();
    assert_eq!(restored["ls"], json!("lsVal"));
    assert_eq!(restored["token"], json!("tok-123"));
    assert_eq!(restored["hasDate"], json!("2026-01-02T03:04:05.000Z"));
    assert_eq!(restored["idx"], json!(["byRole"]));
    restored_ctx.close().await.unwrap();

    // 3. APIRequestContext shared cookie jar, redirects, failOnStatusCode.
    let api = ctx.request();
    let login = api
        .post(
            "/api/login",
            &ApiRequestOptions {
                data: Some(b"hello".to_vec()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(login.ok());
    let login_json = login.json().unwrap();
    assert_eq!(login_json["body"], json!("hello"));
    assert_eq!(login_json["xCtx"], json!("from-ctx"));

    // Page sees non-HttpOnly cookie set by APIRequestContext, and adds its own cookie.
    assert_eq!(
        page.evaluate("document.cookie").await.unwrap(),
        json!("vis=yes")
    );
    page.evaluate("document.cookie = 'from_page=abc; Path=/'")
        .await
        .unwrap();

    let echo = api
        .get(
            "/api/echo",
            &ApiRequestOptions {
                params: vec![("k".into(), "v 1".into())],
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let echo_json = echo.json().unwrap();
    let cookie_hdr = echo_json["cookie"].as_str().unwrap();
    assert!(cookie_hdr.contains("api_tok=secret99"), "{cookie_hdr}");
    assert!(cookie_hdr.contains("from_page=abc"), "{cookie_hdr}");
    assert_eq!(echo_json["q"]["k"], json!("v 1"));

    let no_redir = api
        .get(
            "/api/redir",
            &ApiRequestOptions {
                max_redirects: Some(0),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(no_redir.status, 307);

    let failed = api
        .get(
            "/api/fail",
            &ApiRequestOptions {
                fail_on_status_code: true,
                ..Default::default()
            },
        )
        .await;
    assert!(failed.is_err());

    // 4. route.fetch() + fulfill(from_response) with mutation.
    let mut routes = page.intercept().await.unwrap();
    let route_task = tokio::spawn(async move {
        while let Some(req) = routes.recv().await {
            if req.url.ends_with("/api/data") {
                let resp = req.fetch(&RouteFetchOptions::default()).await.unwrap();
                let mut val = resp.json().unwrap();
                val["items"].as_array_mut().unwrap().push(json!("patched"));
                let mut fulfill = Fulfill::from_response(&resp);
                fulfill.body = serde_json::to_vec(&val).unwrap();
                req.fulfill(fulfill).await.unwrap();
            }
        }
    });
    let patched = page
        .evaluate("(async () => (await fetch('/api/data')).json())()")
        .await
        .unwrap();
    assert_eq!(patched["items"], json!(["real", "patched"]));
    route_task.abort();

    ctx.close().await.unwrap();
    eng.shutdown(Duration::from_secs(5)).await.unwrap();
}

#[test]
fn public_reexports_compile() {
    use fluxwright::{
        find_channel, managed_browsers_dir, parse_proxy_url, validate_profile_name, AdaptiveConfig,
        AriaRef, AriaSnapshot, Har, HarContentPolicy, HarLog, HarMode, HarNotFound,
        HarRouteOptions, HarRouter, IgnoreDefaultArgs, MarkdownOptions, ProfileInfo, ProfileStore,
        ProxyLease, ProxyPool, ProxyRotation, ProxyStatus, RecordHarOptions, ResourcePreset,
        SnapshotOptions, WebSocketEvent, Worker, WorkerEvent, COOKIE_BANNER_URL_PATTERNS,
    };
    assert!(!COOKIE_BANNER_URL_PATTERNS.is_empty());
    let _ = std::any::type_name::<AriaRef>();
    let _ = std::any::type_name::<AriaSnapshot>();
    let _ = std::any::type_name::<MarkdownOptions>();
    let _ = std::any::type_name::<SnapshotOptions>();
    let _ = std::any::type_name::<IgnoreDefaultArgs>();
    let _ = std::any::type_name::<ResourcePreset>();
    let _ = std::any::type_name::<AdaptiveConfig>();
    let _ = std::any::type_name::<ProfileInfo>();
    let _ = std::any::type_name::<ProfileStore>();
    let _ = std::any::type_name::<ProxyLease>();
    let _ = std::any::type_name::<ProxyPool>();
    let _ = std::any::type_name::<ProxyRotation>();
    let _ = std::any::type_name::<ProxyStatus>();
    assert!(validate_profile_name("ok_1").is_ok());
    assert!(parse_proxy_url("http://127.0.0.1:8080").is_ok());
    let _ = managed_browsers_dir as fn() -> Option<std::path::PathBuf>;
    assert!(find_channel("bogus-channel").is_err());
    let _ = std::any::type_name::<WebSocketEvent>();
    let _ = std::any::type_name::<Worker>();
    let _ = std::any::type_name::<WorkerEvent>();
    let _ = std::any::type_name::<Har>();
    let _ = std::any::type_name::<HarLog>();
    let _ = std::any::type_name::<HarMode>();
    let _ = std::any::type_name::<HarContentPolicy>();
    let _ = std::any::type_name::<HarNotFound>();
    let _ = std::any::type_name::<HarRouter>();
    let rec = RecordHarOptions::new("example.har");
    let route = HarRouteOptions::default();
    assert_eq!(rec.effective_content_policy(), HarContentPolicy::Embed);
    assert_eq!(route.not_found, HarNotFound::Abort);
}

#[tokio::test(flavor = "multi_thread")]
async fn aria_snapshot_refs_and_markdown_extraction() {
    let app = axum::Router::new()
        .route(
            "/",
            axum::routing::get(|| async {
                axum::response::Html(concat!(
                    "<!doctype html><title>AI Test</title>",
                    "<header><a href='/nav'>Top Nav</a></header>",
                    "<main>",
                    "<h1>Hello Fluxwright</h1>",
                    "<p>See <a href='https://example.com/docs'>Docs</a>.</p>",
                    "<span style='display:none'>HIDDEN SECRET</span>",
                    "<ul><li>One</li><li>Two</li></ul>",
                    "<pre><code>let x = 42;</code></pre>",
                    "<table><tr><th>Col</th><th>Val</th></tr><tr><td>k</td><td>v</td></tr></table>",
                    "<label for='q'>Query</label><input id='q' type='text'>",
                    "<button onclick=\"document.getElementById('out').textContent=document.getElementById('q').value\">Submit</button>",
                    "<div id='out'></div>",
                    "</main>"
                ))
            }),
        )
        .route("/next", axum::routing::get(|| async { axum::response::Html("<p>Next</p>") }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let srv_task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let eng = engine(1, 2).await;
    let page = eng.acquire().await.unwrap();
    page.goto(&base).await.unwrap();

    // Full snapshot dedups child StaticText when parent has the same name.
    let full = page.aria_snapshot().await.unwrap();
    assert!(full.tree.contains("heading \"Hello Fluxwright\""), "{}", full.tree);
    assert!(!full.tree.contains("StaticText \"Submit\""), "{}", full.tree);

    // Interactive snapshot + @eN / ref=eN actions.
    let inter = page
        .aria_snapshot_with(&fluxwright::SnapshotOptions {
            interactive_only: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let input_ref = inter
        .refs
        .iter()
        .find(|r| r.role == "textbox" && r.name == "Query")
        .expect("textbox ref");
    let btn_ref = inter
        .refs
        .iter()
        .find(|r| r.role == "button" && r.name == "Submit")
        .expect("button ref");
    assert!(inter.tree.contains(&format!("[ref={}]", btn_ref.id)));

    page.fill(format!("@{}", input_ref.id), "ai-ok").await.unwrap();
    page.click(format!("ref={}", btn_ref.id)).await.unwrap();
    assert_eq!(page.text_content("#out").await.unwrap().as_deref(), Some("ai-ok"));

    // Clean Markdown extraction: headings, links, lists, code, tables, hidden stripping, main_content_only, selector.
    let md_main = page
        .markdown_with(&fluxwright::MarkdownOptions {
            main_content_only: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(md_main.contains("# Hello Fluxwright"), "{md_main}");
    assert!(md_main.contains("[Docs](https://example.com/docs)"), "{md_main}");
    assert!(md_main.contains("- One"), "{md_main}");
    assert!(md_main.contains("```\nlet x = 42;\n```"), "{md_main}");
    assert!(md_main.contains("| Col | Val |"), "{md_main}");
    assert!(!md_main.contains("HIDDEN SECRET"), "{md_main}");
    assert!(!md_main.contains("Top Nav"), "{md_main}");

    let md_table = page
        .markdown_with(&fluxwright::MarkdownOptions {
            selector: Some("table".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(md_table.starts_with("| Col | Val |"), "{md_table}");

    // Stale @eN ref after navigation must fail immediately as NotActionable.
    page.goto(&format!("{base}/next")).await.unwrap();
    let err = page
        .click(format!("@{}", btn_ref.id))
        .await
        .expect_err("stale ref must fail after navigation");
    assert!(
        matches!(err, fluxwright::Error::Cdp(_)) && err.to_string().contains("unknown element ref"),
        "{err:?}"
    );

    drop(page);
    eng.shutdown(Duration::from_secs(5)).await.unwrap();
    srv_task.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn persistent_profile_reuses_cookies_and_localstorage_across_jobs() {
    let app = axum::Router::new().route(
        "/",
        axum::routing::get(|| async { axum::response::Html("<!doctype html><h1>Profile</h1>") }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let srv_task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let profiles_dir = std::env::temp_dir()
        .join(format!("fluxwright-int-prof-{}-{stamp}", std::process::id()));

    let eng = BrowserEngine::builder()
        .max_browsers(1)
        .max_contexts_per_browser(1)
        .memory_ceiling_mb(16_384)
        .acquire_timeout(Duration::from_secs(60))
        .profiles_dir(&profiles_dir)
        .build()
        .await
        .unwrap();

    // Job 1: set cookie + localStorage and persist on close().
    let p1 = eng.acquire_job(&JobOptions::default().profile("acct_1")).await.unwrap();
    p1.goto(&format!("{base}/")).await.unwrap();
    p1.evaluate("document.cookie = 'fw_sid=token123; Path=/'; localStorage.setItem('fw_theme', 'dark');")
        .await
        .unwrap();
    p1.close().await.unwrap();

    // Job 2: loads saved state, sees cookie + localStorage, mutates with persist_profile(false).
    let p2 = eng
        .acquire_job(&JobOptions::default().profile("acct_1").persist_profile(false))
        .await
        .unwrap();
    p2.goto(&format!("{base}/")).await.unwrap();
    let cookie = p2.evaluate("document.cookie").await.unwrap();
    assert!(cookie.as_str().unwrap().contains("fw_sid=token123"), "{cookie}");
    assert_eq!(p2.evaluate("localStorage.getItem('fw_theme')").await.unwrap(), "dark");
    p2.evaluate("localStorage.setItem('fw_theme', 'light')").await.unwrap();
    p2.close().await.unwrap();

    // Job 3: persist_profile(false) must not overwrite prior state.
    let p3 = eng.acquire_job(&JobOptions::default().profile("acct_1")).await.unwrap();
    p3.goto(&format!("{base}/")).await.unwrap();
    assert_eq!(p3.evaluate("localStorage.getItem('fw_theme')").await.unwrap(), "dark");
    // Rapid document.cookie mutations immediately before storage_state() must not race
    // Chromium's async SetCookieFromString IPC, including after warming CookieJar's cache.
    let _ = p3.evaluate("document.cookie").await.unwrap();
    for i in 0..10 {
        let expected = format!("v{i}");
        p3.evaluate(&format!("document.cookie = 'fw_iter={expected}; Path=/'"))
            .await
            .unwrap();
        let state = p3.storage_state().await.unwrap();
        let seen = state
            .cookies
            .iter()
            .find(|c| c.name == "fw_iter")
            .map(|c| c.value.as_str());
        assert_eq!(seen, Some(expected.as_str()), "iteration {i}: {state:?}");
    }
    // Rapid document.cookie mutation followed immediately by ApiRequestContext::storage_state()
    // (context_cookies) and clear_cookies() must flush Chromium's async SetCookieFromString IPC (VIR-60).
    p3.evaluate("document.cookie = 'fw_clear=before; Path=/'")
        .await
        .unwrap();
    let api_state = p3.request().storage_state().await.unwrap();
    assert!(
        api_state
            .cookies
            .iter()
            .any(|c| c.name == "fw_clear" && c.value == "before"),
        "{api_state:?}"
    );
    p3.evaluate("document.cookie = 'fw_clear=after; Path=/'")
        .await
        .unwrap();
    p3.clear_cookies().await.unwrap();
    assert!(p3.request().storage_state().await.unwrap().cookies.is_empty());
    drop(p3);

    let _ = std::fs::remove_dir_all(&profiles_dir);
    eng.shutdown(Duration::from_secs(5)).await.unwrap();
    srv_task.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn snapshot_diff_and_som_mask_screenshots() {
    use fluxwright::{
        decode_png, ImageFormat, ScreenshotAnimations, ScreenshotCaret, ScreenshotOptions,
        SnapshotOptions,
    };

    let app = axum::Router::new().route(
        "/",
        axum::routing::get(|| async {
            axum::response::Html(concat!(
                "<!doctype html><style>",
                "body{margin:0;background:#fff}",
                "#go{position:fixed;left:10px;top:90px;width:90px;height:32px}",
                "#in{position:fixed;left:110px;top:90px;width:120px;height:32px}",
                "#wrap{position:fixed;left:0;top:0;width:200px;height:80px;background:#fff}",
                "#secret{position:fixed;left:10px;top:10px;width:60px;height:60px;background:#fff}",
                "#caret-box{position:fixed;left:240px;top:90px;width:120px;height:32px}",
                "@keyframes pulse{0%{opacity:1}50%{opacity:.2}100%{opacity:1}}",
                "#anim{position:fixed;left:240px;top:10px;width:40px;height:40px;background:#00f;animation:pulse 1s infinite}",
                "</style>",
                "<div id='wrap'><div id='secret'>Secret</div><div id='host'></div></div>",
                "<button id='go' onclick=\"document.getElementById('out').innerHTML='<button id=added>Added</button>'\">Go</button>",
                "<input id='in' aria-label='Name' type='text'>",
                "<input id='caret-box' aria-label='Caret' type='text'>",
                "<div id='anim'></div>",
                "<div id='out'>idle</div>",
                "<script>",
                "const sh=document.getElementById('host').attachShadow({mode:'open'});",
                "sh.innerHTML='<div id=shadow-secret style=\"position:fixed;left:100px;top:10px;width:60px;height:60px;background:#fff\">S</div>';",
                "</script>"
            ))
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let srv_task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let eng = engine(1, 1).await;
    let page = eng
        .acquire_job(&JobOptions::default().viewport(600, 400))
        .await
        .unwrap();
    page.goto(&format!("{base}/")).await.unwrap();

    // 1. Diff-only snapshot lifecycle: initial -> unchanged -> mutated -> reset.
    let diff_opts = SnapshotOptions {
        diff: true,
        ..Default::default()
    };
    let init_snap = page.snapshot_with(&diff_opts).await.unwrap();
    assert!(!init_snap.is_diff, "{init_snap:?}");
    assert!(init_snap.changed, "{init_snap:?}");
    assert!(init_snap.tree.contains("button \"Go\""), "{}", init_snap.tree);

    let same_snap = page.snapshot_with(&diff_opts).await.unwrap();
    assert!(same_snap.is_diff, "{same_snap:?}");
    assert!(!same_snap.changed, "{same_snap:?}");
    assert_eq!(same_snap.tree, "(no changes)");
    // Live refs stay valid even on unchanged diff responses.
    let go_ref = same_snap
        .refs
        .iter()
        .find(|r| r.role == "button" && r.name == "Go")
        .expect("live button ref when unchanged")
        .clone();

    // 2. Set-of-Marks screenshot (PNG, JPEG, WebP) leaves last_snapshot intact and cleans overlay.
    let som_png = page
        .screenshot_with(&ScreenshotOptions {
            annotate: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(decode_png(&som_png).is_ok());
    assert_eq!(
        page.evaluate("document.getElementById('__fluxwright_som_overlay') === null")
            .await
            .unwrap(),
        true
    );
    let som_jpeg = page
        .screenshot_with(&ScreenshotOptions {
            annotate: true,
            format: ImageFormat::Jpeg,
            quality: Some(80),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(som_jpeg.starts_with(&[0xFF, 0xD8]));
    let som_webp = page
        .screenshot_with(&ScreenshotOptions {
            annotate: true,
            format: ImageFormat::Webp,
            quality: Some(80),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(som_webp.starts_with(b"RIFF") && &som_webp[8..12] == b"WEBP");

    // Verify annotate: true did NOT clobber cached baseline snapshot.
    let still_same = page.snapshot_with(&diff_opts).await.unwrap();
    assert!(still_same.is_diff);
    assert!(!still_same.changed);
    assert_eq!(still_same.tree, "(no changes)");

    // Clicking live ref mutates DOM, producing a compact diff on next diff: true snapshot.
    page.click(format!("@{}", go_ref.id)).await.unwrap();
    let changed_snap = page.aria_snapshot_with(&diff_opts).await.unwrap();
    assert!(changed_snap.is_diff, "{changed_snap:?}");
    assert!(changed_snap.changed, "{changed_snap:?}");
    assert!(changed_snap.tree.contains("+ "), "{}", changed_snap.tree);
    assert!(
        changed_snap.tree.contains("button \"Added\""),
        "{}",
        changed_snap.tree
    );

    // Explicit diff: false resets baseline.
    let full_snap = page.snapshot().await.unwrap();
    assert!(!full_snap.is_diff);
    assert!(full_snap.changed);
    let after_reset = page.snapshot_with(&diff_opts).await.unwrap();
    assert!(after_reset.is_diff);
    assert!(!after_reset.changed);
    assert_eq!(after_reset.tree, "(no changes)");

    // 3. Screenshot masking (including open Shadow DOM), animations: disabled, caret: hide.
    page.click("#caret-box").await.unwrap();
    let masked_png = page
        .screenshot_with(&ScreenshotOptions {
            mask: vec!["#secret".into(), "#shadow-secret".into()],
            mask_color: Some("#00FF00".into()),
            animations: Some(ScreenshotAnimations::Disabled),
            caret: Some(ScreenshotCaret::Hide),
            ..Default::default()
        })
        .await
        .unwrap();
    fn px(img: &fluxwright::RgbaImage, x: u32, y: u32) -> &[u8] {
        let off = ((y * img.width + x) * 4) as usize;
        &img.data[off..off + 4]
    }
    let decoded = decode_png(&masked_png).unwrap();
    assert_eq!(px(&decoded, 40, 40), &[0, 255, 0, 255]);
    assert_eq!(px(&decoded, 130, 40), &[0, 255, 0, 255]);
    assert_eq!(
        page.evaluate(
            "!document.getElementById('__fluxwright_mask_overlay') && !document.getElementById('__fluxwright_screenshot_style')"
        )
        .await
        .unwrap(),
        true
    );

    // Locator element screenshot with mask also colors masked element and cleans up overlay.
    let elem_masked = page
        .locator("#wrap")
        .screenshot_with(&ScreenshotOptions {
            mask: vec!["#secret".into()],
            mask_color: Some("#FF0000".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    let elem_img = decode_png(&elem_masked).unwrap();
    assert_eq!(px(&elem_img, 40, 40), &[255, 0, 0, 255]);
    assert_eq!(
        page.evaluate("document.getElementById('__fluxwright_mask_overlay') === null")
            .await
            .unwrap(),
        true
    );

    // Reject invalid mask_color upfront.
    let bad_color = page
        .screenshot_with(&ScreenshotOptions {
            mask: vec!["#secret".into()],
            mask_color: Some("red; background:url(x)".into()),
            ..Default::default()
        })
        .await
        .expect_err("invalid mask_color must error");
    assert!(bad_color.to_string().contains("mask_color"), "{bad_color}");

    // Empty about:blank handles annotate: true cleanly without crashing.
    page.goto("about:blank").await.unwrap();
    let blank_som = page
        .screenshot_with(&ScreenshotOptions {
            annotate: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(decode_png(&blank_som).is_ok());

    page.close().await.unwrap();
    eng.shutdown(Duration::from_secs(5)).await.unwrap();
    srv_task.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn page_clock_controls_time_timers_and_navigations() {
    use axum::{response::Html, routing::get, Router};
    use fluxwright::{ClockInstallOptions, ClockTicks, ClockTime};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = Router::new()
        .route(
            "/step1",
            get(|| async {
                Html(
                    r#"<!doctype html><script>
                    window.__bootNow = Date.now();
                    window.__bootIso = new Date().toISOString();
                    window.__events = [];
                    window.__rafCount = 0;
                    window.__intervalCount = 0;
                    setTimeout(() => {
                        window.__events.push('t1500:' + Date.now());
                        Promise.resolve().then(() => {
                            setTimeout(() => window.__events.push('micro:' + Date.now()), 100);
                        });
                    }, 1500);
                    const iv = setInterval(() => {
                        window.__intervalCount++;
                        window.__events.push('iv:' + window.__intervalCount + ':' + Date.now());
                    }, 1000);
                    window.__stopIv = () => clearInterval(iv);
                    requestAnimationFrame((ts) => {
                        window.__rafCount++;
                        window.__rafTs = ts;
                    });
                    </script>"#,
                )
            }),
        )
        .route(
            "/step2",
            get(|| async {
                Html(
                    r#"<!doctype html><script>
                    window.__step2Now = Date.now();
                    window.__step2Iso = new Date().toISOString();
                    window.__step2Instance = new Date() instanceof Date;
                    window.__step2DateFn = typeof Date();
                    window.__step2Utc = Date.UTC(2024, 1, 2, 8, 0, 0);
                    window.__step2Parse = Date.parse('2024-02-02T08:00:00Z');
                    </script>"#,
                )
            }),
        );
    let srv = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let base = format!("http://127.0.0.1:{port}");

    let eng = engine(1, 1).await;
    let page = eng.acquire().await.unwrap();

    // Install fake clock at 2024-02-02T08:00:00Z and pause at the same instant before goto.
    let t0 = 1_706_860_800_000_i64;
    page.clock()
        .install_with(&ClockInstallOptions {
            time: Some(ClockTime::from("2024-02-02T08:00:00Z")),
        })
        .await
        .unwrap();
    page.clock().pause_at(t0).await.unwrap();

    page.goto(&format!("{base}/step1")).await.unwrap();
    assert_eq!(page.evaluate("window.__bootNow").await.unwrap(), json!(t0));
    assert_eq!(
        page.evaluate("window.__bootIso").await.unwrap(),
        json!("2024-02-02T08:00:00.000Z")
    );

    // Paused clock keeps Date.now() and performance.now() steady across real time.
    let perf0 = page.evaluate("performance.now()").await.unwrap().as_f64().unwrap();
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(page.evaluate("Date.now()").await.unwrap(), json!(t0));
    assert_eq!(page.evaluate("performance.now()").await.unwrap().as_f64().unwrap(), perf0);
    assert_eq!(page.evaluate("window.__intervalCount").await.unwrap(), json!(0));

    // run_for advances chronologically: interval fires at 1000 and 2000; timeout at 1500 + microtask at 1600; rAF fires.
    page.clock().run_for(2500).await.unwrap();
    let perf1 = page.evaluate("performance.now()").await.unwrap().as_f64().unwrap();
    assert!((perf1 - perf0 - 2500.0).abs() < 1e-6, "perf0={perf0} perf1={perf1}");
    assert_eq!(page.evaluate("Date.now()").await.unwrap(), json!(t0 + 2500));
    assert_eq!(page.evaluate("window.__intervalCount").await.unwrap(), json!(2));
    assert_eq!(page.evaluate("window.__rafCount").await.unwrap(), json!(1));
    assert_eq!(
        page.evaluate("window.__events").await.unwrap(),
        json!([
            format!("iv:1:{}", t0 + 1000),
            format!("t1500:{}", t0 + 1500),
            format!("micro:{}", t0 + 1600),
            format!("iv:2:{}", t0 + 2000),
        ])
    );

    // fast_forward jumps by "05:00" (300_000 ms), firing the 1s interval AT MOST ONCE.
    page.clock().fast_forward("05:00").await.unwrap();
    assert_eq!(page.evaluate("window.__intervalCount").await.unwrap(), json!(3));
    assert_eq!(
        page.evaluate("Date.now()").await.unwrap(),
        json!(t0 + 2500 + 300_000)
    );
    page.evaluate("window.__stopIv()").await.unwrap();

    // Persistence across goto while paused.
    page.goto(&format!("{base}/step2")).await.unwrap();
    assert_eq!(
        page.evaluate("window.__step2Now").await.unwrap(),
        json!(t0 + 2500 + 300_000)
    );
    assert_eq!(page.evaluate("window.__step2Instance").await.unwrap(), json!(true));
    assert_eq!(page.evaluate("window.__step2DateFn").await.unwrap(), json!("string"));
    assert_eq!(page.evaluate("window.__step2Utc").await.unwrap(), json!(t0));
    assert_eq!(page.evaluate("window.__step2Parse").await.unwrap(), json!(t0));

    // set_fixed_time freezes Date.now() / new Date() while timers & performance.now() still advance.
    let fixed_ts = 1_735_689_600_000_i64; // 2025-01-01T00:00:00Z
    page.clock().set_fixed_time("2025-01-01T00:00:00Z").await.unwrap();
    page.evaluate("window.__fixedTimerFired = 0; setTimeout(() => { window.__fixedTimerFired = Date.now(); }, 200);")
        .await
        .unwrap();
    let perf_before_fixed = page.evaluate("performance.now()").await.unwrap().as_f64().unwrap();
    page.clock().run_for(500).await.unwrap();
    let perf_after_fixed = page.evaluate("performance.now()").await.unwrap().as_f64().unwrap();
    assert!((perf_after_fixed - perf_before_fixed - 500.0).abs() < 1e-6);
    assert_eq!(page.evaluate("Date.now()").await.unwrap(), json!(fixed_ts));
    assert_eq!(page.evaluate("window.__fixedTimerFired").await.unwrap(), json!(fixed_ts));

    // set_system_time updates Date.now() without freezing and without firing timers.
    page.clock().set_system_time(t0).await.unwrap();
    assert_eq!(page.evaluate("Date.now()").await.unwrap(), json!(t0));

    // resume allows real wall-clock ticking and fires scheduled timers naturally.
    page.evaluate("window.__resumedFired = false; setTimeout(() => { window.__resumedFired = true; }, 40);")
        .await
        .unwrap();
    page.clock().resume().await.unwrap();
    tokio::time::sleep(Duration::from_millis(120)).await;
    assert_eq!(page.evaluate("window.__resumedFired").await.unwrap(), json!(true));
    assert!(page.evaluate("Date.now()").await.unwrap().as_i64().unwrap() > t0);

    // Input validation rejects negative/NaN/malformed values cleanly.
    assert!(page.clock().fast_forward(-1).await.is_err());
    assert!(page.clock().run_for(f64::NAN).await.is_err());
    assert!(page.clock().fast_forward("01:60").await.is_err());
    assert!(page.clock().fast_forward("bad").await.is_err());
    assert!(page.clock().install_with(&ClockInstallOptions { time: Some(ClockTime::from(f64::NAN)) }).await.is_err());
    assert!(page.clock().pause_at("").await.is_err());
    assert!(page.clock().set_fixed_time("2024-02-30T00:00:00Z").await.is_err());
    let _ = ClockTicks::from("00:01:05");

    page.close().await.unwrap();
    eng.shutdown(Duration::from_secs(5)).await.unwrap();
    srv.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn page_and_context_route_times_and_fallback_overrides() {
    use axum::{body::Bytes, extract::Request, routing::any, Json, Router};
    use fluxwright::{Fulfill, Overrides, RouteOptions, UrlPattern};

    let app = Router::new()
        .route("/home", axum::routing::get(|| async { "home" }))
        .route(
            "/echo/{*rest}",
        any(|req: Request| async move {
            let method = req.method().to_string();
            let uri = req.uri().to_string();
            let headers: serde_json::Map<String, serde_json::Value> = req
                .headers()
                .iter()
                .map(|(k, v)| (k.as_str().to_string(), json!(v.to_str().unwrap_or(""))))
                .collect();
            let body_bytes = axum::body::to_bytes(req.into_body(), 1024 * 64)
                .await
                .unwrap_or_else(|_| Bytes::new());
            let body = String::from_utf8_lossy(&body_bytes).into_owned();
            Json(json!({
                "method": method,
                "uri": uri,
                "headers": headers,
                "body": body,
            }))
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let srv = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let base = format!("http://127.0.0.1:{port}");

    let eng = engine(1, 1).await;
    let ctx = eng.acquire_context().await.unwrap();

    // Context route acts as the outer fallback below page routes.
    let ctx_seen = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let ctx_seen_c = ctx_seen.clone();
    ctx.route("**/echo/*", move |route| {
        let log = ctx_seen_c.clone();
        async move {
            let hdr = route.request().header("x-outer").unwrap_or("none").to_string();
            let mid = route.request().header("x-mid").unwrap_or("none").to_string();
            log.lock().unwrap().push(format!(
                "{} {} outer={hdr} mid={mid} body={:?}",
                route.request().method(),
                route.request().url(),
                route.request().post_data()
            ));
            route.fallback(Overrides::default()).await
        }
    })
    .await
    .unwrap();

    let page = ctx.new_page().await.unwrap();
    page.goto(&format!("{base}/home")).await.unwrap();

    // Older page route inspects accumulated overrides when coming from outer route, adds X-Mid, and falls back to context route.
    page.route("**/echo/*", |route| async move {
        let mut headers = route.request().headers().to_vec();
        if route.request().header("x-outer").is_some() {
            assert_eq!(route.request().header("x-outer"), Some("from-outer"));
            assert_eq!(route.request().method(), "POST");
            assert_eq!(route.request().post_data(), Some("outer-payload"));
            headers.push(("X-Mid".into(), "from-mid".into()));
            let origin = route.request().url().split("/echo/").next().unwrap();
            route
                .fallback(Overrides {
                    url: Some(format!("{origin}/echo/rewritten?ok=1")),
                    headers: Some(headers),
                    ..Default::default()
                })
                .await
        } else {
            assert_eq!(route.request().method(), "GET");
            assert_eq!(route.request().post_data(), None);
            headers.push(("X-Mid".into(), "direct-only".into()));
            route
                .fallback(Overrides {
                    headers: Some(headers),
                    ..Default::default()
                })
                .await
        }
    })
    .await
    .unwrap();

    // Newer page route with times: 2 falls back with overrides (decrementing even on fallback!).
    let double_err = Arc::new(std::sync::Mutex::new(false));
    let double_err_c = double_err.clone();
    page.route_with(
        UrlPattern::from("**/echo/start"),
        move |route| {
            let double_err_c = double_err_c.clone();
            async move {
                let mut headers = route.request().headers().to_vec();
                headers.push(("X-Outer".into(), "from-outer".into()));
                route
                    .fallback(Overrides {
                        method: Some("POST".into()),
                        headers: Some(headers),
                        post_data: Some(b"outer-payload".to_vec()),
                        ..Default::default()
                    })
                    .await
                    .unwrap();
                // Second answer on same route fails.
                if route.fulfill(Fulfill::default()).await.is_err() {
                    *double_err_c.lock().unwrap() = true;
                }
                Ok(())
            }
        },
        RouteOptions { times: Some(2) },
    )
    .await
    .unwrap();

    // Route with times: 0 never runs.
    let zero_hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let zero_hits_c = zero_hits.clone();
    page.route_with(
        "**/echo/start",
        move |route| {
            zero_hits_c.fetch_add(1, Ordering::SeqCst);
            async move { route.fulfill(Fulfill { body: b"never".to_vec(), ..Default::default() }).await }
        },
        RouteOptions { times: Some(0) },
    )
    .await
    .unwrap();

    // Requests 1 and 2 hit the outer times:2 handler -> mid page handler -> context handler -> server.
    for _ in 0..2 {
        let res = page
            .evaluate("fetch('/echo/start').then(r => r.json())")
            .await
            .unwrap();
        assert_eq!(res["method"], json!("POST"));
        assert_eq!(res["uri"], json!("/echo/rewritten?ok=1"));
        assert_eq!(res["headers"]["x-outer"], json!("from-outer"));
        assert_eq!(res["headers"]["x-mid"], json!("from-mid"));
        assert_eq!(res["body"], json!("outer-payload"));
    }
    assert!(*double_err.lock().unwrap());
    assert_eq!(zero_hits.load(Ordering::SeqCst), 0);

    // Request 3: times:2 handler is gone, so /echo/start hits the older **/echo/* route directly (without x-outer).
    let third = page
        .evaluate("fetch('/echo/start').then(r => r.json())")
        .await
        .unwrap();
    assert_eq!(third["method"], json!("GET"));
    assert_eq!(third["uri"], json!("/echo/start"));
    assert_eq!(third["headers"]["x-mid"], json!("direct-only"));
    assert!(third["headers"].get("x-outer").is_none());

    let seen = ctx_seen.lock().unwrap();
    assert_eq!(seen.len(), 3);
    assert!(seen[0].contains("outer=from-outer mid=from-mid"));
    assert!(seen[1].contains("outer=from-outer mid=from-mid"));
    assert!(seen[2].contains("outer=none mid=direct-only"));
    drop(seen);

    page.close().await.unwrap();
    ctx.close().await.unwrap();
    eng.shutdown(Duration::from_secs(5)).await.unwrap();
    srv.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn snapshot_revision_guardrails_and_cookie_banner_blocking() {
    use axum::{http::header::CONTENT_TYPE, response::Html, routing::get, Router};
    use fluxwright::{ScreenshotOptions, SnapshotOptions, COOKIE_BANNER_URL_PATTERNS};

    assert!(COOKIE_BANNER_URL_PATTERNS.contains(&"*cdn.cookielaw.org/*"));
    assert!(COOKIE_BANNER_URL_PATTERNS.contains(&"*consent.cookiebot.com/*"));

    let seen = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let js_route = |path: &'static str, body: &'static str| {
        let seen = seen.clone();
        get(move || {
            seen.lock().unwrap().push(path.into());
            async move { ([(CONTENT_TYPE, "application/javascript")], body) }
        })
    };

    let app = Router::new()
        .route(
            "/",
            get(|| async {
                Html(concat!(
                    "<!doctype html><title>Guardrails</title>",
                    "<label for='name'>Name</label><input id='name' aria-label='Name' type='text'>",
                    "<button id='save' onclick=\"document.getElementById('out').textContent=document.getElementById('name').value\">Save</button>",
                    "<div id='out'>idle</div>",
                    "<script src='/app.js'></script>",
                    "<script src='/cmp/cdn.cookielaw.org/otSDKStub.js'></script>",
                    "<script src='/cmp/consent.cookiebot.com/uc.js'></script>",
                    "<script src='/custom-tracker.js'></script>"
                ))
            }),
        )
        .route("/next", get(|| async { Html("<!doctype html><title>Next</title><p>Done</p>") }))
        .route("/app.js", js_route("/app.js", "window.__app = true;"))
        .route(
            "/cmp/cdn.cookielaw.org/otSDKStub.js",
            js_route("/cmp/cdn.cookielaw.org/otSDKStub.js", "window.__cmp = true;"),
        )
        .route(
            "/cmp/consent.cookiebot.com/uc.js",
            js_route("/cmp/consent.cookiebot.com/uc.js", "window.__bot = true;"),
        )
        .route(
            "/custom-tracker.js",
            js_route("/custom-tracker.js", "window.__tracker = true;"),
        );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let srv = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let eng = engine(1, 2).await;

    // 1. block_cookie_banners(true) + block_url_patterns blocks CMP scripts and custom trackers while keeping app.js.
    let blocked_page = eng
        .acquire_job(
            &JobOptions::default()
                .block_cookie_banners(true)
                .block_url_patterns(["*custom-tracker.js*"]),
        )
        .await
        .unwrap();
    blocked_page.goto(&format!("{base}/")).await.unwrap();
    assert_eq!(
        blocked_page
            .evaluate("[window.__app === true, window.__cmp === true, window.__bot === true, window.__tracker === true]")
            .await
            .unwrap(),
        json!([true, false, false, false])
    );
    {
        let reqs = seen.lock().unwrap();
        assert!(reqs.iter().any(|p| p == "/app.js"), "{reqs:?}");
        assert!(!reqs.iter().any(|p| p.contains("cookielaw")), "{reqs:?}");
        assert!(!reqs.iter().any(|p| p.contains("cookiebot")), "{reqs:?}");
        assert!(!reqs.iter().any(|p| p.contains("custom-tracker")), "{reqs:?}");
    }

    // 2. Snapshot revisions increment across snapshots & navigations; pinned @eN@rK catches stale refs.
    let s1 = blocked_page
        .aria_snapshot_with(&SnapshotOptions {
            interactive_only: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(s1.revision >= 1);
    let input_ref = s1
        .refs
        .iter()
        .find(|r| r.role == "textbox" && r.name == "Name")
        .expect("textbox ref");
    let btn_ref = s1
        .refs
        .iter()
        .find(|r| r.role == "button" && r.name == "Save")
        .expect("button ref");

    // Non-cache-updating annotated screenshot keeps revision intact so pinned @eN@rK still works.
    let _ = blocked_page
        .screenshot_with(&ScreenshotOptions {
            annotate: true,
            ..Default::default()
        })
        .await
        .unwrap();

    blocked_page
        .fill(format!("@{}@r{}", input_ref.id, s1.revision), "pinned-ok")
        .await
        .unwrap();
    blocked_page
        .click(format!("ref={}@r{}", btn_ref.id, s1.revision))
        .await
        .unwrap();
    assert_eq!(
        blocked_page.text_content("#out").await.unwrap().as_deref(),
        Some("pinned-ok")
    );

    let s2 = blocked_page.aria_snapshot().await.unwrap();
    assert_eq!(s2.revision, s1.revision + 1);

    let stale_after_snap = blocked_page
        .click(format!("@{}@r{}", btn_ref.id, s1.revision))
        .await
        .expect_err("old snapshot revision must fail");
    let msg1 = stale_after_snap.to_string();
    assert!(
        matches!(stale_after_snap, fluxwright::Error::Cdp(_))
            && msg1.contains(&format!("stale snapshot rev={}", s1.revision))
            && msg1.contains(&format!("current rev={}", s2.revision)),
        "{msg1}"
    );

    // Navigation bumps revision immediately even before the next snapshot.
    blocked_page.goto(&format!("{base}/next")).await.unwrap();
    let stale_after_nav = blocked_page
        .click(format!("@{}@r{}", btn_ref.id, s2.revision))
        .await
        .expect_err("pre-navigation revision must fail immediately");
    let msg2 = stale_after_nav.to_string();
    assert!(
        matches!(stale_after_nav, fluxwright::Error::Cdp(_))
            && msg2.contains(&format!("stale snapshot rev={}", s2.revision)),
        "{msg2}"
    );
    let s3 = blocked_page.aria_snapshot().await.unwrap();
    assert!(s3.revision > s2.revision);
    blocked_page.close().await.unwrap();

    // 3. Default JobOptions does NOT block CMP scripts.
    seen.lock().unwrap().clear();
    let default_page = eng.acquire_job(&JobOptions::default()).await.unwrap();
    default_page.goto(&format!("{base}/")).await.unwrap();
    assert_eq!(
        default_page
            .evaluate("[window.__app === true, window.__cmp === true, window.__bot === true, window.__tracker === true]")
            .await
            .unwrap(),
        json!([true, true, true, true])
    );
    default_page.close().await.unwrap();

    eng.shutdown(Duration::from_secs(5)).await.unwrap();
    srv.abort();
}

/// `pages` counts open page leases, not contexts: one context with two tabs is two pages.
#[tokio::test(flavor = "multi_thread")]
async fn metrics_count_pages_not_contexts() {
    let eng = engine(1, 1).await;
    let ctx = eng.acquire_context().await.unwrap();
    let first = ctx.new_page().await.unwrap();
    let second = ctx.new_page().await.unwrap();
    let m = eng.metrics().await;
    assert_eq!((m.contexts, m.pages), (1, 2));
    drop(second);
    assert_eq!(eng.metrics().await.pages, 1);
    drop(first);
    drop(ctx);
    eng.shutdown(Duration::from_secs(5)).await.unwrap();
}
