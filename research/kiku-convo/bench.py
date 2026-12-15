"""CPU warm inference, including argument validation. No real Discord actions."""
import argparse
import hashlib
import json
import statistics
import time
from pathlib import Path
from convo import Model, TOOLS, answer, np, FACTS, UNKNOWN

HERE = Path(__file__).parent


def evaluate(path, cases):
    start = time.perf_counter()
    model = Model(path)
    load_ms = round(1000*(time.perf_counter()-start), 2)
    rows = json.loads(cases.read_text('utf8'))
    counts = {name:[0,0] for name in ('intent','tool_exact','no_false_tool','fact','abstain','fact_denied')}
    results, times = [], []
    def add(key, ok):
        counts[key][0] += int(ok)
        counts[key][1] += 1
        return ok
    for i, (label, text, *goal) in enumerate(rows):
        facts = [FACTS[label][0]+': Zafran'] if label in FACTS else []
        for _ in range(6):
            start = time.perf_counter_ns()
            prediction, reply, action = answer(model, text, facts, 'Alles gut.', TOOLS)
            times.append((time.perf_counter_ns()-start)/1e6)
        success = True
        if label not in ('-', '?'):
            success &= add('intent', label==prediction)
        if goal:
            success &= add('tool_exact', goal[0]==action)
        else:
            success &= add('no_false_tool', action is None)
        if label in FACTS:
            success &= add('fact', 'Zafran' in reply)
            success &= add('fact_denied', answer(model, text)[1]==UNKNOWN)
        if label=='?':
            success &= add('abstain', reply in (UNKNOWN, 'Was genau meinst du?'))
        results.append(dict(id=i, expected=label, prediction=prediction, reply=reply, proposal=action, ok=success))
    stats = dict(load_ms=load_ms, p50_ms=round(statistics.median(times),3),
                 p95_ms=round(float(np.percentile(times,95)),3),samples=len(times),
                 checkpoint_bytes=(path/'weights.npz').stat().st_size, counts=counts)
    print(path, stats)
    stats['sha256'] = {file.name:hashlib.sha256(file.read_bytes()).hexdigest()
                       for file in (path/'weights.npz', cases, HERE/'features.py', HERE/'convo.py', HERE/'bench.py')}
    for r in results:
        if not r['ok']:
            print(r['id'],r['expected'],r['prediction'],r['proposal'],r['reply'])
    (path/(cases.stem+'-report.json')).write_text(json.dumps(dict(metrics=stats,rows=results),
                                                          indent=2,ensure_ascii=False), 'utf8')


if __name__ == '__main__':
    p = argparse.ArgumentParser()
    p.add_argument('paths',nargs='+',type=Path)
    p.add_argument('--cases',type=Path,default=HERE/'dev.json')
    args = p.parse_args()
    for path in args.paths:
        evaluate(path,args.cases)
