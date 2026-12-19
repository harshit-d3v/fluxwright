"""Read-only validation of a completed Fluxwright chaos trace, or a partial checkpoint."""
from collections import Counter
from pathlib import Path
import json,re,sys
root=Path(sys.argv[1])
lines=(root/'progress.log').read_text().splitlines()
events=[tuple(map(int,m.groups())) for line in lines if (m:=re.fullmatch(r'signal pid=(\d+) born=(\d+) parent=Some\(Pid\((\d+)\)\) age=(\d+)',line))]
assert len(events)==sum(line.startswith("signal ") for line in lines)
samples=[(int(m[1]),int(m[2]),int(m[3])) for line in lines if (m:=re.match(r'rss sample=(\d+) tree_mb=(\d+) driver_bytes=(\d+)',line))]
assert [s[0] for s in samples]==list(range(len(samples)))
identity=Counter((p,b) for p,b,_,_ in events)
parents={par for _,_,par,_ in events}
ages=[age for *_,age in events]
progress=[s for s in lines if s.startswith("progress ")]
out=dict(samples=len(samples),signals=len(events),unique=len(identity),parents=sorted(parents),
         min_age=min(ages,default=None),last_progress=progress[-1] if progress else None,
         driver_first_bytes=samples[0][2],driver_last_bytes=samples[-1][2],
         failures_logged=sum(line.startswith("failure ") for line in lines))
assert len(events)==len(identity) and len(parents)<=1 and all(age>=5 for age in ages)
if (root/"exit.status").exists():
    record=json.loads((root/"latest.json").read_text())[0]
    assert record["memory_samples_mb"]==[s[1] for s in samples]
    assert record["browsers_killed"]==len(identity)>0
    assert round(record["jobs"]*record["failure_rate"])==out["failures_logged"]
    series=record["memory_samples_mb"][1:]
    n=len(series)
    assert n>=90
    q=n//4
    first,last=max(series[:q]),max(series[-q:])
    slope=(last-first)*60/(n-q)
    assert abs(record["rss_slope_mb_per_hour"]-slope)<1e-8
    out.update(first_peak=first,last_peak=last,slope_mb_h=slope,exit=int((root/"exit.status").read_text()))
print(json.dumps(out,indent=2))
