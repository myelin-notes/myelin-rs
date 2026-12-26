"""Resume the matrix by completed workload, with a fresh reader for each writer."""
import itertools
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

os.chdir(Path(__file__).parent)
models = sys.argv[1] if len(sys.argv) > 1 else 'TRABC'
trials = int(sys.argv[2]) if len(sys.argv) > 2 else 1
raw = Path(os.getenv('OUTPUT', 'measurements.jsonl'))
controls = {'SEQUENCE', 'FORWARD', 'CHURN', 'SNAP_OUT', 'SNAP_IN'} & os.environ.keys()
if controls:
    raise SystemExit(f'Unset experimental controls before running the matrix: {controls}')
done = set()
if raw.exists():
    for row in map(json.loads, raw.read_text().splitlines()):
        done.add(tuple(row[k] for k in ('model', 'n', 'p', 'f', 'trial')))

with tempfile.TemporaryDirectory() as temp:
    file = temp + '/snapshot'
    for trial, n, p, f, model in itertools.product(
        range(trials), [1000, 10000, 100000], [12, 96], [0, 10, 50], models
    ):
        if (model, n, p, f, trial) in done:
            continue
        cmd = (['node', '--expose-gc', '--max-old-space-size=10000', 'tauri.cjs']
               if model == 'T' else [os.getenv('BIN', 'target/release/canvas-matrix'), model])
        cmd += list(map(str, [n, p, f]))
        result = {'trial': trial}
        for stage in ['SNAP_OUT', 'SNAP_IN']:
            print(time.strftime('%T'), model, n, p, f, trial, stage, flush=True)
            data = subprocess.check_output(
                cmd, env=dict(os.environ, **{stage: file}, RAYON_NUM_THREADS='4'), text=True
            )
            part = json.loads(data.strip().splitlines()[-1])
            result.update(part)
            assert result['bytes'] == os.stat(file).st_size
        with raw.open('a') as fh:
            print(json.dumps(result, separators=(',', ':')), file=fh)
