"""Run by compare.py with explicit binaries and loopback fixture."""
from contextlib import contextmanager
import json, os, sys, time

tool, port, count = sys.argv[1:]
binary = os.environ["FLUXWRIGHT_CHROMIUM"]
args = ["--headless=new", "--window-size=1280,720", "--disable-background-networking",
        "--disable-component-update", "--disable-dev-shm-usage", "--no-first-run",
        "--no-default-browser-check", "--hide-scrollbars", "--mute-audio"]
if os.getenv("FLUXWRIGHT_NO_SANDBOX")=="1":
    args += ["--no-sandbox", "--disable-setuid-sandbox"]
expr = "document.querySelector('#result').textContent"

@contextmanager
def open_page():
    if tool == "playwright":
        from playwright.sync_api import sync_playwright
        with sync_playwright() as pw:
            browser = pw.chromium.launch(executable_path=binary, headless=True, args=args)
            try:
                page = browser.new_page(no_viewport=True)
                def load(url):
                    page.goto(url,wait_until="load",timeout=30000)
                    return page.evaluate(expr)
                yield load
            finally:
                browser.close()
    elif tool == "selenium":
        from selenium import webdriver
        from selenium.webdriver.chrome.service import Service
        options=webdriver.ChromeOptions()
        options.binary_location=binary
        for arg in args:
            options.add_argument(arg)
        with webdriver.Chrome(options=options,service=Service(os.environ["CHROMEDRIVER"])) as driver:
            driver.set_page_load_timeout(30)
            driver.set_script_timeout(30)
            def load(url):
                driver.get(url)
                return driver.execute_script("return "+expr)
            yield load
    else:
        raise ValueError(tool)

with open_page() as load:
    rows=[]
    for i in range(10+int(count)):
        if i==10:
            print("READY",flush=True)
            started=time.monotonic()
        t=time.monotonic()
        try:
            ok=load(f"http://127.0.0.1:{int(port)}/job/{i}")==f"ready-{i}"
        except Exception as exc:
            print(type(exc).__name__,file=sys.stderr)
            ok=False
        ms=(time.monotonic()-t)*1000
        if i<10:
            assert ok, "warmup failed"
        else:
            rows.append([ms,ok])
    print(json.dumps({"seconds":time.monotonic()-started,"rows":rows}),flush=True)
