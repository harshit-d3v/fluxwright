"""Real Safari reference smoke test, only for macOS with remote automation enabled."""
import json, platform, sys, threading, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

class Page(BaseHTTPRequestHandler):
    def log_message(self,*args): pass
    def do_GET(self):
        body=b"<!doctype html><title>Shared fixture</title><p>loaded</p>"
        self.send_response(200)
        self.send_header("Content-Type","text/html; charset=utf-8")
        self.send_header("Content-Length",str(len(body)))
        self.end_headers()
        self.wfile.write(body)

def check(driver,url):
    caps=driver.capabilities
    if caps["browserName"].lower() != "safari":
        raise RuntimeError("Expected released Safari")
    driver.set_page_load_timeout(30)
    driver.set_script_timeout(30)
    driver.get(url)
    result=driver.execute_async_script("""
        const done=arguments[arguments.length-1];
        Promise.resolve([document.title,document.querySelector('p').textContent,42]).then(done);
    """)
    if result!=["Shared fixture","loaded",42]:
        raise RuntimeError("DOM contract failed")
    if not driver.get_screenshot_as_png().startswith(b"\x89PNG\r\n\x1a\n"):
        raise RuntimeError("Screenshot was not PNG")
    return {"browser":caps["browserName"],"version":caps["browserVersion"],
            "macOS":platform.mac_ver()[0],"DOM":result,"PNG":True}

if __name__=="__main__":
    if sys.platform!="darwin" or not Path("/usr/bin/safaridriver").is_file():
        raise SystemExit("Unavailable: requires macOS and Apple's /usr/bin/safaridriver")
    from selenium import webdriver
    from selenium.webdriver.safari.service import Service
    with ThreadingHTTPServer(("127.0.0.1",0),Page) as server:
        threading.Thread(target=server.serve_forever,daemon=True).start()
        try:
            for _ in range(3):
                with webdriver.Safari(service=Service("/usr/bin/safaridriver")) as browser:
                    print(json.dumps(check(browser,f"http://127.0.0.1:{server.server_port}/")),flush=True)
        finally:
            server.shutdown()
