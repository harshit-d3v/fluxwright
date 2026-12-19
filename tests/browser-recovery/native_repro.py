"""Run focused native checks in isolated test processes. Invoke from repo root."""
import argparse, json, os, platform, signal, subprocess, sys, time
from pathlib import Path

CASES = {
    ("fluxwright","firefox"): [
        "drives_firefox_over_bidi",
        "document_capture_and_print_preserve_page_state",
        "common_page_contract",
        "isolated_engine_jobs_use_fresh_profiles",
        "native_input_survives_missing_element_and_invalid_key",
        "page_logs_are_routed_and_isolated",
        "pooled_jobs_reuse_process_without_sharing_site_data",
        "cancelled_and_failed_jobs_discard_worker",
        "pooled_page_waits_resize_and_timeout_recovery",
        "concurrent_workers_drain_during_shutdown",
    ],
    ("fluxwright-server","http"): [
        "guard_reaps_stalled_case",
        "executes_init_script_and_tag_steps",
        "live_screencast_and_human_in_the_loop_job",
        "live_screencast_attaches_to_cdp_gateway_session",
        "sync_scrape_returns_multiple_formats_in_one_call",
    ],
    ("fluxwright-cli","cluster_e2e"): ["cluster_coordinator_and_workers_e2e","cluster_log_reader_does_not_hold_runtime_shutdown"],
    ("fluxwright-cdp",None): [
        "browser::tests::local_devtools_handshake_is_bounded_and_retryable_at_launch",
        "launch::tests::stalled_port_read_does_not_block_banner_or_deadline",
        "launch::tests::discovery_runtime_can_exit_with_open_stderr_writer",
        "launch::tests::noisy_stderr_does_not_starve_devtools_port_file",
        "launch::tests::try_read_port_file_parses_formats_and_incomplete_files",
    ] + (["launch::tests::wait_devtools_url_fails_fast_when_child_exits"] if os.name=="nt" else [])
}

def build(package, target):
    args = ["cargo","test","--locked","--no-run","--message-format=json","-p",package]
    args += ["--test",target] if target else ["--lib"]
    if target == "firefox":
        args += ["--features","firefox"]
    proc = subprocess.run(args, stdout=subprocess.PIPE, text=True)
    binaries = []
    for line in proc.stdout.splitlines():
        msg = json.loads(line)
        if msg.get("reason") == "compiler-message" and msg["message"]["level"] == "error":
            print(msg["message"]["rendered"], file=sys.stderr)
        if msg.get("executable") and msg["profile"]["test"] and msg["target"]["name"] == (target or package.replace("-","_")):
            binaries.append(msg["executable"])
    proc.check_returncode()
    if len(binaries)!=1:
        raise RuntimeError(f"Expected a single test executable, got {binaries}")
    return binaries[0]

def run(binary,case,limit,ignored):
    started=time.monotonic()
    p=subprocess.Popen([binary]+(["--ignored"] if ignored else [])+["--exact",case,"--nocapture","--test-threads=1"],
                       stdout=subprocess.PIPE,stderr=subprocess.STDOUT,text=True,
                       errors="replace",start_new_session=os.name!="nt")
    try:
        log=p.communicate(timeout=limit)[0]
        result="passed" if p.returncode==0 and "test result: ok. 1 passed" in log else "failed"
    except subprocess.TimeoutExpired:
        if os.name=="nt":
            subprocess.run(["taskkill","/T","/F","/PID",str(p.pid)],check=False,timeout=15)
        else:
            os.killpg(p.pid,signal.SIGKILL)
        log=p.communicate(timeout=15)[0]
        result="timed-out"
    return dict(case=case,result=result,seconds=round(time.monotonic()-started,3),log=log)

if __name__=="__main__":
    ap=argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--rounds",type=int,default=3)
    ap.add_argument("--timeout",type=int,default=210)
    ap.add_argument("--out",type=Path,required=True)
    ap.add_argument("--package",choices=[k[0] for k in CASES])
    args=ap.parse_args()
    if args.timeout<1 or args.rounds<1:
        ap.error("Use positive timeout and rounds.")
    if not os.environ.get("FLUXWRIGHT_CHROMIUM"):
        ap.error("Set FLUXWRIGHT_CHROMIUM to an explicit native browser executable.")
    if args.package=="fluxwright" and not os.environ.get("FLUXWRIGHT_FIREFOX"):
        ap.error("Set FLUXWRIGHT_FIREFOX to an explicit native Firefox executable.")
    info=dict(firefox=os.environ.get("FLUXWRIGHT_FIREFOX"),host=platform.system(),arch=platform.machine(),browser=os.environ["FLUXWRIGHT_CHROMIUM"],
              head=subprocess.check_output(["git","rev-parse","HEAD"],text=True).strip())
    failed=False
    with args.out.open("x",encoding="utf-8") as out:
        for key,cases in CASES.items():
            if key[1]=="firefox" and not args.package and not os.environ.get("FLUXWRIGHT_FIREFOX"):
                continue
            if args.package and key[0]!=args.package:
                continue
            exe=build(*key)
            for r in range(args.rounds):
                for case in cases:
                    item=run(exe,case,args.timeout,key[1]=="firefox")
                    print(json.dumps(dict(**info,round=r+1,**item)),file=out,flush=True)
                    print(case,item["result"],item["seconds"],flush=True)
                    failed |= item["result"]!="passed"
    sys.exit(int(failed))
