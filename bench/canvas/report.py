"""Generate per-workload medians and report any regressions against Tauri."""
import csv
import itertools
import json
import statistics
from pathlib import Path

root = Path(__file__).parent
keys = ['n', 'p', 'f', 'model']
rows = list(map(json.loads, (root / 'measurements.jsonl').read_text().splitlines()))
fields = sorted(set.union(*(set(r) for r in rows)) - set(keys + ['trial']))
cases = {}
for case in itertools.product([1000, 10000, 100000], [12, 96], [0, 10, 50], 'TRABC'):
    group = [r for r in rows if tuple(r[k] for k in keys) == case]
    assert sorted(r['trial'] for r in group) == list(range(1 if case[-1] == 'T' else 3)), case
    assert all(r.keys() == group[0].keys() for r in group)
    cases[case] = dict(zip(keys, case), trials=len(group), **{
        k: statistics.median(r[k] for r in group) for k in fields if k in group[0]
    })
assert len(rows) == 234
with (root / 'results.csv').open('w') as out:
    writer = csv.DictWriter(out, keys + ['trials'] + fields)
    writer.writeheader()
    writer.writerows(cases.values())
for model in 'ABC':
    for k in fields:
        ratios = [(r[k] / t[k], case) for case, r in cases.items()
                  if case[-1] == model and k in r
                  and (t := cases[case[:-1] + ('T',)]).get(k) and r[k] > t[k]]
        if ratios:
            print(model, k, len(ratios), 'worse, worst ratio and case', max(ratios))

# Keep integrated R separate from the pre-D5 reference series.
current = list(map(json.loads, (root / 'integrated.jsonl').read_text().splitlines()))
assert len(current) == 54
with (root / 'integrated.csv').open('w') as out:
    columns = sorted(set.union(*(set(r) for r in current)) - set(keys + ['trial']))
    writer = csv.DictWriter(out, keys + ['trials'] + columns)
    writer.writeheader()
    for case in itertools.product([1000, 10000, 100000], [12, 96], [0, 10, 50], 'R'):
        group = [r for r in current if tuple(r[k] for k in keys) == case]
        assert sorted(r['trial'] for r in group) == [0, 1, 2]
        assert all(r.keys() == group[0].keys() for r in group)
        writer.writerow(dict(zip(keys, case), trials=3, **{
            k: statistics.median(r[k] for r in group) for k in columns if k in group[0]
        }))
