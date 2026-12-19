"""Single-tab local comparison. Run sequentially on the same host after other tasks finish."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import argparse, importlib.metadata, json, math, os, platform, psutil, re, subprocess, sys, threading, time

class Fixture(BaseHTTPRequestHandler):
    def log_message(self,*a): pass
    def do_GET(self):
        match=re.fullmatch("/job/([0-9]+)",self.path)
        if not match:
            self.send_error(404)
            return
        body=("<!doctype html><meta charset=utf-8><title>Local task</title><main>"
              + "<p>Row with plain text</p>"*100
              + "<output id=result></output></main>"
              + "<script>document.querySelector('#result').textContent='ready-"+match[1]+"'</script>").encode()
        self.send_response(200)
        self.send_header("Cache-Control","no-store")
        self.send_header("Content-Type","text/html; charset=utf-8")
        self.send_header("Content-Length",str(len(body)))
        self.end_headers()
        self.wfile.write(body)

def run(tool,port,n):
    if tool.startswith("fluxwright"):
        cmd=[os.environ["FLUX_DRIVER"],str(port),str(n),tool]
    else:
        cmd=[sys.executable,str(Path(__file__).with_name("driver.py")),tool,str(port),str(n)]
    proc=subprocess.Popen(cmd,stdout=subprocess.PIPE,text=True)
    root=psutil.Process(proc.pid)
    ready=threading.Event()
    done=threading.Event()
    samples=[]
    def monitor():
        while not done.wait(.05):
            if not ready.is_set(): continue
            try:
                group=[root]+root.children(recursive=True)
                total=0
                for item in group:
                    try: total+=item.memory_info().rss
                    except psutil.NoSuchProcess: pass
                samples.append(total)
            except psutil.NoSuchProcess: return
    worker=threading.Thread(target=monitor,daemon=True)
    worker.start()
    data=None
    for line in proc.stdout:
        if line.strip()=="READY": ready.set()
        elif line.startswith("{"):
            done.set()
            data=json.loads(line)
    done.set()
    worker.join()
    if proc.wait() or not data or len(data["rows"])!=n or not samples:
        raise RuntimeError(f"{tool} did not finish a complete measured run")
    data.update(tool=tool,peak_tree_mib=max(samples)/2**20,rss_samples=len(samples))
    return data

def percentile(values,p):
    return sorted(values)[math.ceil(len(values)*p)-1] if values else None

def summarize(records):
    out={}
    for tool in dict.fromkeys(r["tool"] for r in records):
        runs=[r for r in records if r["tool"]==tool]
        lat=[ms for r in runs for ms,ok in r["rows"] if ok]
        out[tool]=dict(attempts=sum(len(r["rows"]) for r in runs),successes=len(lat),
            p50_ms=percentile(lat,.50),p95_ms=percentile(lat,.95),p99_ms=percentile(lat,.99),
            successful_jobs_s=len(lat)/sum(r["seconds"] for r in runs),
            max_tree_mib=max(r["peak_tree_mib"] for r in runs),
            round_peaks_mib=[r["peak_tree_mib"] for r in runs])
    return out

if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("target",type=Path)
    parser.add_argument("jobs",type=int)
    parser.add_argument("--memory-profiles",action="store_true")
    args=parser.parse_args()
    if args.jobs < 1:
        parser.error("jobs must be positive")
    target=args.target
    target.mkdir()
    n=args.jobs
    tools=["fluxwright","playwright","selenium"]
    if args.memory_profiles:
        tools.extend(["fluxwright-windowless","fluxwright-low"])
    metadata={"tools":tools, "rounds":len(tools), "jobs_per_round":n, "os":platform.platform(),"python":sys.version,"browser":os.environ["FLUXWRIGHT_CHROMIUM"],
              "driver_version":subprocess.check_output([os.environ["CHROMEDRIVER"],"--version"],text=True).strip(),
              "browser_version":subprocess.check_output([os.environ["FLUXWRIGHT_CHROMIUM"],"--version"],text=True).strip(),
              "versions":{p:importlib.metadata.version(p) for p in ("selenium","playwright","psutil")},
              "affinity":psutil.Process().cpu_affinity()}
    (target/"metadata.json").write_text(json.dumps(metadata,indent=2))
    records=[]
    with ThreadingHTTPServer(("127.0.0.1",0),Fixture) as server:
        threading.Thread(target=server.serve_forever,daemon=True).start()
        for r in range(len(tools)):
            for tool in tools[r:]+tools[:r]:
                record=run(tool,server.server_port,n)
                records.append(record)
                (target/f"{r+1}-{tool}.json").write_text(json.dumps(record))
                print(r+1,tool,round(record["seconds"],3),flush=True)
        server.shutdown()
    summary=summarize(records)
    (target/"summary.json").write_text(json.dumps(summary,indent=2))
    print(json.dumps(summary))
