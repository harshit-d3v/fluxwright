"""Audit sequential soak events. Do not use on concurrent job streams."""
from pathlib import Path
from collections import Counter
import csv,json,sys,re

def audit(folder):
    rows=[]
    job=0
    current=None
    signals=set()
    launches={}
    for line in (folder/'trace.log').read_text().splitlines():
        if line.startswith('signal '):
            pid=int(re.search(r'pid=(\d+)',line)[1])
            assert pid not in signals
            signals.add(pid)
        if not line.startswith('{'):
            continue
        item=json.loads(line)
        if item.get('target')!='fluxwright_attempt':
            continue
        f=item['fields']
        event=f['event']
        if event=='job':
            assert current is None and f['job']==job+1
            job=f['job']
            attempt=0
        elif event=='acquire':
            assert job and current is None and attempt==f['attempt']<=3
            current=dict(run=folder.name,job=job,attempt=attempt,start_s=round(float(item['timestamp'].strip().rstrip('s')),4),launches=0,launch_retries=0,setup_retries=0,transport_pids=[],connected_pids=[],lease_pid=0,lease_ms='')
            reservation_launches=0
        elif event=='setup_retry':
            assert current and not current['lease_pid'] and not current['setup_retries']
            current['setup_retries']=1
            reservation_launches=0
        elif event=='start':
            # A reservation may reuse a slot (0), start a browser (1), or
            # retry a failed launch (2). A new reservation starts afresh.
            assert current and reservation_launches<2
            current['launch_retries']+=reservation_launches
            reservation_launches+=1
            current['launches']+=1
        elif event=='transport':
            current['transport_pids'].append(f['pid'])
            launches[f['pid']]=current
        elif event=='connected':
            assert launches[f['pid']] is current
            if f['ok']:
                current['connected_pids'].append(f['pid'])
        elif event=='lease':
            assert not current['lease_pid'] and f['attempt']==attempt
            current.update(lease_pid=f['pid'],lease_ms=f['elapsed_ms'])
        elif event=='end':
            assert f['attempt']==attempt and f['pid']==current['lease_pid']
            assert not f['ok'] or f['pid']
            phase=('success' if f['ok'] else 'execution' if f['pid'] else
                   'acquisition' if current['connected_pids'] or not current['launches'] else 'startup')
            current.update(outcome=phase,elapsed_ms=f['elapsed_ms'],retryable=f['retryable'])
            for k in ['transport_pids','connected_pids']:
                current[k]=' '.join(map(str,current[k]))
            rows.append(current)
            current=None
            attempt+=1
    assert current is None and job>0
    assert signals.issubset(launches)
    for i,r in enumerate(rows):
        r['terminal']=i+1==len(rows) or rows[i+1]['job']!=r['job']
        assert r['terminal'] or r['retryable']
    rec,=json.loads((folder/'latest.json').read_text())
    assert rec['jobs']==job and rec['job_retries']==len(rows)-job
    assert len(signals)==rec['browsers_killed']
    assert (len(signals)==0)==bool(json.loads((folder/'context.json').read_text()).get('control_no_fault'))
    assert sum(r['outcome']!='success' and r['terminal'] for r in rows)==round(rec['failure_rate']*job)
    assert sum(r['launch_retries'] for r in rows)==rec['launch_retries']
    print(folder.name,'jobs',job,'attempts',len(rows),'outcomes',dict(Counter(r['outcome'] for r in rows)),'terminal',dict(Counter(r['outcome'] for r in rows if r['terminal'])),file=sys.stderr)
    return rows

if __name__=='__main__':
    folders=[Path(n)/"latest.json" for n in sys.argv[1:]]
    if not folders: raise SystemExit("Pass at least one sequential run directory")
    data=[r for path in folders for r in audit(path.parent)]
    writer=csv.DictWriter(sys.stdout,fieldnames=list(data[0]),lineterminator='\n')
    writer.writeheader()
    writer.writerows(data)
