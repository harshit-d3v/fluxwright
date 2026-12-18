"""Audit terminal outcomes independently of overlapping browser launches."""
import json, re, sys
from pathlib import Path
print("run,jobs,attempts,success,no_lease_failure,after_lease_failure,signals,launches")
paths = sorted(Path(sys.argv[1]).glob("*/context.json"))
if not paths:
    raise SystemExit("No completed runs found")
for path in paths:
    root = path.parent
    ctx = json.loads(path.read_text())
    record, = json.loads((root/"latest.json").read_text())
    workers = ctx["workers"]
    assert workers in (0, 5) and len(ctx["cpus"]) == 1
    assert ctx["background_actual_nice"] == ctx["background_policy"] == [0]*workers
    assert min(ctx["background_cpu_seconds"],default=1) > 0 and not ctx.get("worker_exited_early")
    assert len(ctx["background_cpu_seconds"]) == workers
    attempts, launches, signals = [], set(), set()
    active = None
    for line in (root/"trace.log").read_text().splitlines():
        if line.startswith("signal "):
            pid = int(re.search(r"pid=(\d+)",line)[1])
            assert pid in launches and pid not in signals
            signals.add(pid)
        if not line.startswith("{"):
            continue
        item = json.loads(line)
        if item.get("target") != "fluxwright_attempt":
            continue
        f = item["fields"]
        event = f["event"]
        if event == "transport":
            launches.add(f["pid"])
        elif event == "job":
            assert f["job"] == len(attempts)+1 and active is None
            attempts.append([])
        elif event == "acquire":
            assert active is None and f["attempt"] == len(attempts[-1])
            active = 0
        elif event == "lease":
            assert active == 0 and f["pid"] in launches
            active = f["pid"]
        elif event == "end":
            assert active == f["pid"] and f["attempt"] == len(attempts[-1])
            assert not f["ok"] or active
            attempts[-1].append(f)
            active = None
    assert active is None and len(attempts) == record["jobs"]
    assert len(signals) == record["browsers_killed"]
    assert record["leaked_processes"] == record["leaked_temp_dirs"] == ctx["leftovers"] == 0
    assert record["open_fds_start"] == record["open_fds_end"]
    assert all(1 <= len(a) <= 4 for a in attempts)
    assert (ctx["exit"] == 0) == (record["failure_rate"] == 0)
    assert all(f["retryable"] and not f["ok"] for a in attempts for f in a[:-1])
    total = sum(map(len, attempts))
    assert total - len(attempts) == record["job_retries"]
    failed = [a[-1] for a in attempts if not a[-1]["ok"]]
    assert len(failed) == round(record["failure_rate"]*len(attempts))
    early = sum(f["pid"] == 0 for f in failed)
    print(root.name,len(attempts),total,len(attempts)-len(failed),early,len(failed)-early,len(signals),len(launches),sep=",")
