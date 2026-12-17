"""Binding methods and page options that no other test calls, each run once against Chrome."""

import os
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

import pytest

from fluxwright import Error
from fluxwright.sync_api import sync_playwright

SETUP_JS = """() => {
    window.__events = [];
    const log = (e) => window.__events.push(`${e.target.id}:${e.type}`);
    document.getElementById('src').addEventListener('mousedown', log);
    document.getElementById('dst').addEventListener('mouseup', log);
    document.getElementById('pad').addEventListener('mousedown', log);
    document.getElementById('pad').addEventListener('mouseup', log);
    const k = document.getElementById('k');
    k.addEventListener('keydown', (e) => window.__events.push(`k:keydown:${e.key}`));
    k.addEventListener('keyup', (e) => window.__events.push(`k:keyup:${e.key}`));
}"""

GEOLOCATION_JS = """() => new Promise((ok, err) => navigator.geolocation.getCurrentPosition(
    (p) => ok([p.coords.latitude, p.coords.longitude]), err))"""


class _Handler(BaseHTTPRequestHandler):
    def _reply(self, status: int, reason: str, body: bytes, content_type: str) -> None:
        self.send_response(status, reason)
        self.send_header("Content-Type", content_type)
        self.send_header("X-Gaps", "one")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(body)

    def do_GET(self) -> None:
        if self.path == "/teapot":
            self._reply(418, "Short And Stout", b"tea", "text/plain")
        else:
            self._reply(200, "OK", b"<title>gaps</title>", "text/html")

    def do_HEAD(self) -> None:
        self._reply(200, "OK", b'{"method": "HEAD"}', "application/json")

    def do_PATCH(self) -> None:
        self.rfile.read(int(self.headers.get("Content-Length") or 0))
        self._reply(200, "OK", b'{"method": "PATCH"}', "application/json")

    def log_message(self, *args: object) -> None:
        pass


def test_binding_api_gaps() -> None:
    server = ThreadingHTTPServer(("127.0.0.1", 0), _Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    base = f"http://127.0.0.1:{server.server_address[1]}"
    try:
        with sync_playwright() as p:
            browser = p.chromium.launch(max_browsers=1)
            try:
                # set_default_navigation_timeout, set_viewport_size, get_by_text, nth, drag_to,
                # mouse and keyboard down/up.
                page = browser.new_page()
                page.set_default_navigation_timeout(15_000)
                page.set_viewport_size({"width": 640, "height": 480})
                assert page.evaluate("() => [innerWidth, innerHeight]") == [640, 480]
                page.goto(
                    "data:text/html,<p>first</p><p>second</p><span>Unique Label</span>"
                    "<div id=src style='position:absolute;left:20px;top:100px;width:30px;height:30px'></div>"
                    "<div id=dst style='position:absolute;left:200px;top:100px;width:30px;height:30px'></div>"
                    "<div id=pad style='position:absolute;left:20px;top:200px;width:50px;height:50px'></div>"
                    "<input id=k style='position:absolute;left:20px;top:300px'>"
                )
                page.evaluate(SETUP_JS)
                assert page.get_by_text("Unique Label").text_content() == "Unique Label"
                assert page.locator("p").nth(1).text_content() == "second"
                page.locator("#src").drag_to(page.locator("#dst"))
                page.mouse.move(45, 225)
                page.mouse.down()
                page.mouse.up()
                page.click("#k")
                page.keyboard.down("Shift")
                page.keyboard.up("Shift")
                assert page.evaluate("() => window.__events") == [
                    "src:mousedown",
                    "dst:mouseup",
                    "pad:mousedown",
                    "pad:mouseup",
                    "k:keydown:Shift",
                    "k:keyup:Shift",
                ]

                # Dialog.default_value and Dialog.dismiss.
                seen = []

                def on_dialog(dialog) -> None:
                    seen.append((dialog.type, dialog.message, dialog.default_value))
                    if dialog.type == "prompt":
                        dialog.accept("typed")
                    else:
                        dialog.dismiss()

                page.on("dialog", on_dialog)
                assert page.evaluate("() => prompt('Name?', 'preset')") == "typed"
                assert page.evaluate("() => confirm('Sure?')") is False
                assert seen == [("prompt", "Name?", "preset"), ("confirm", "Sure?", "")]

                # Request.resource_type and Response.status_text on a navigation (goto returns None).
                types = []
                page.on("request", lambda request: types.append(request.resource_type))
                with page.expect_response(lambda r: r.url.endswith("/teapot")) as info:
                    page.goto(f"{base}/teapot")
                res = info.value
                assert res.status == 418
                assert res.status_text == "Short And Stout"
                assert "document" in types, types
                page.close()

                # APIRequestContext head/patch/dispose; APIResponse status_text/headers_array/dispose.
                ctx = browser.new_context()
                try:
                    head = ctx.request.head(f"{base}/api")
                    assert head.status == 200
                    assert head.status_text == "OK"
                    assert any(
                        h["name"].lower() == "x-gaps" and h["value"] == "one" for h in head.headers_array()
                    ), head.headers_array()
                    head.dispose()
                    patched = ctx.request.patch(f"{base}/api", data={"a": 1})
                    assert patched.json() == {"method": "PATCH"}
                    patched.dispose()
                    ctx.request.dispose()
                finally:
                    ctx.close()

                # Page options: offline, java_script_enabled, geolocation with permissions, is_mobile.
                offline = browser.new_page(offline=True)
                offline.goto("data:text/html,<title>t</title>")
                assert offline.evaluate("() => navigator.onLine") is False
                with pytest.raises(Error):
                    offline.goto(f"{base}/")
                offline.close()

                no_js = browser.new_page(java_script_enabled=False)
                no_js.goto("data:text/html,<title>static</title><script>document.title = 'ran'</script>")
                assert no_js.title() == "static"
                no_js.close()

                located = browser.new_page(
                    geolocation={"latitude": 35.68, "longitude": 139.69},
                    permissions=["geolocation"],
                )
                located.goto(f"{base}/")
                assert located.evaluate(GEOLOCATION_JS) == [35.68, 139.69]
                located.close()

                mobile = browser.new_page(is_mobile=True, viewport={"width": 390, "height": 800})
                mobile.goto("data:text/html,<meta name=viewport content='width=device-width'><title>m</title>")
                assert mobile.evaluate("() => innerWidth") == 390
                mobile.close()
            finally:
                browser.close()
    finally:
        server.shutdown()


def _find_chrome() -> str:
    """Chrome's path: FLUXWRIGHT_CHROMIUM, else where the CI runners (and most machines) have it."""
    if os.environ.get("FLUXWRIGHT_CHROMIUM"):
        return os.environ["FLUXWRIGHT_CHROMIUM"]
    candidates = {
        "win32": [
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
        ],
        "darwin": ["/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"],
    }.get(sys.platform, ["/usr/bin/google-chrome", "/usr/bin/google-chrome-stable", "/usr/bin/chromium", "/usr/bin/chromium-browser"])
    for path in candidates:
        if os.path.exists(path):
            return path
    raise AssertionError(f"no Chrome in {candidates}; set FLUXWRIGHT_CHROMIUM")


def test_connect_over_cdp_to_a_running_chrome(tmp_path) -> None:
    """connect_over_cdp to a Chrome started elsewhere: only its error path was tested. Chrome
    writes its debugging address to DevToolsActivePort in its profile."""
    profile = tmp_path / "profile"
    args = [
        _find_chrome(),
        "--headless=new",
        "--remote-debugging-port=0",
        f"--user-data-dir={profile}",
        "--no-first-run",
        "--no-default-browser-check",
        "about:blank",
    ]
    if os.environ.get("FLUXWRIGHT_NO_SANDBOX"):
        args.insert(1, "--no-sandbox")
    chrome = subprocess.Popen(args, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        ws_url = None
        for _ in range(200):
            try:
                port, path = (profile / "DevToolsActivePort").read_text().splitlines()[:2]
                ws_url = f"ws://127.0.0.1:{port.strip()}{path.strip()}"
                break
            except (OSError, ValueError):
                time.sleep(0.1)
        assert ws_url, "Chrome wrote no DevToolsActivePort within 20 s"
        with sync_playwright() as p:
            remote = p.chromium.connect_over_cdp(ws_url)
            try:
                page = remote.new_page()
                page.goto("data:text/html,<title>over-cdp</title>")
                assert page.title() == "over-cdp"
                page.close()
            finally:
                remote.close()
    finally:
        chrome.kill()
        chrome.wait(timeout=10)
