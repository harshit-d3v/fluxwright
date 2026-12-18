"""Recount recorded signal targets and failures from the pressure runs."""
from pathlib import Path
import json, re
import sys
root=Path(sys.argv[1])
print('run,cpus,workers,jobs,failed,exits,launch_retries,job_retries,leftovers,leaked_processes,exit,jobs_per_second,p95_ms,peak_mb')
for path in sorted(root.rglob('latest.json')):
    src=path.parent
    if not (src/'context.json').exists():
        continue
    context=json.loads((src/'context.json').read_text())
    record,=json.loads(path.read_text())
    leased=set()
    signals=set()
    failed=0
    for line in (src/'trace.log').read_text().splitlines():
        if line.startswith('failure '):
            failed+=1
        if line.startswith('first_lease '):
            leased.add(int(re.search(r'pid=(\d+)',line)[1]))
        if line.startswith('signal '):
            pid,born,age=map(int,re.fullmatch(r'signal pid=(\d+) born=(\d+) parent=Some\(Pid\(\d+\)\) age=(\d+)',line).groups())
            assert age>=5 and (pid,born) not in signals
            if src.name.startswith(('ready','combined')):
                assert pid in leased
            signals.add((pid,born))
    assert failed==round(record['failure_rate']*record['jobs'])
    assert len(signals)==record['browsers_killed']
    assert (len(signals)==0)==bool(context.get('control_no_fault'))
    print(src.relative_to(root),len(context.get('cpus',[context['cpu']])),context['workers'],record['jobs'],failed,len(signals),record['launch_retries'],record['job_retries'],context['leftovers'],record['leaked_processes'],context['exit'],round(record['jobs_per_second'],4),record['p95_latency_ms'],record['peak_memory_mb'],sep=',')
