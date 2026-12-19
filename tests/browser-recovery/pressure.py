"""Run a local Chromium chaos probe on one Linux CPU with equal-priority workers."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys

# A parent identity check prevents a worker surviving an interrupted harness.
WORKER = """
import hashlib, os, sys
parent = int(sys.argv[1])
data = bytes(65536)
while os.getppid() == parent:
    hashlib.sha256(data).digest()
"""


def cpu_scope(root=Path("/sys/fs/cgroup")):
    """Record visible cgroup v2 counters. These include concurrent workloads."""
    try:
        rows = (root / "cpu.stat").read_text().splitlines()
        values = {name: int(value) for name, value in (row.split() for row in rows)}
        return {"quota": (root / "cpu.max").read_text().strip(), "counters": values}
    except (OSError, ValueError):
        return None


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("workers", type=int, choices=(0, 5))
    parser.add_argument("minutes", type=int, choices=range(1, 11))
    parser.add_argument("--cpu-rendering", action="store_true",
                        help="run the labeled headless CPU rendering variant")
    args = parser.parse_args()
    browser = os.environ.get("FLUXWRIGHT_CHROMIUM")
    if not browser or not Path(browser).is_file() or not os.access(browser, os.X_OK):
        parser.error("Set FLUXWRIGHT_CHROMIUM to an executable path")
    cpu = min(os.sched_getaffinity(0))
    os.sched_setaffinity(0, [cpu])
    dest = args.output.resolve()
    dest.mkdir()
    tmp = dest / "tmp"
    tmp.mkdir()
    binary = args.binary.resolve(strict=True)
    env = dict(os.environ, TMPDIR=str(tmp), FLUXWRIGHT_RSS_TRACE="1",
               FLUXWRIGHT_ATTEMPT_TRACE="1")
    command = [
        sys.executable, str(Path(__file__).with_name("reap.py")), str(binary),
        "--tools", "fluxwright", "--scenario", "soak", "--soak-minutes",
        str(args.minutes), "--chaos", "--assert-soak",
        "--max-rss-slope-mb-per-hour", "50", "--out", str(dest),
    ]
    if args.cpu_rendering:
        command.append("--soak-cpu-rendering")
    info = dict(cpu_rendering=args.cpu_rendering, cpus=[cpu], cpu=cpu, workers=args.workers, minutes=args.minutes,
                sha256=hashlib.sha256(binary.read_bytes()).hexdigest(),
                browser=browser, pilot="FLUXWRIGHT_PILOT" in env,
                background_cpu_seconds=[], background_actual_nice=[],
                background_policy=[])
    info["cgroup_before"] = cpu_scope()
    workers = []
    try:
        for _ in range(args.workers):
            workers.append(subprocess.Popen(
                [sys.executable, "-c", WORKER, str(os.getpid())]))
        with (dest / "trace.log").open("x") as out:
            info["exit"] = subprocess.run(
                command, env=env, stdout=out, stderr=subprocess.STDOUT).returncode
    finally:
        try:
            for proc in workers:
                if proc.poll() is not None:
                    info["worker_exited_early"] = True
                    continue
                fields = Path("/proc", str(proc.pid), "stat").read_text().rsplit(")", 1)[1].split()
                ticks = int(fields[11]) + int(fields[12])
                info["background_cpu_seconds"].append(ticks / os.sysconf("SC_CLK_TCK"))
                info["background_actual_nice"].append(int(fields[16]))
                info["background_policy"].append(int(fields[38]))
        finally:
            for proc in workers:
                if proc.poll() is None:
                    proc.terminate()
                proc.wait()
            info["cgroup_after"] = cpu_scope()
            info["leftovers"] = len(list(tmp.iterdir()))
            (dest / "context.json").write_text(json.dumps(info, indent=2))
    print(info)
    return info["exit"] or int(bool(info.get("worker_exited_early") or info["leftovers"]))


if __name__ == "__main__":
    sys.exit(main())
