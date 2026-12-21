"""Measure one real Tauri split after the original matrix's delete operation."""
import json
import os
from pathlib import Path
import subprocess
import tempfile

os.chdir(Path(__file__).parent)
raw = Path("splits.jsonl")
done = {(r["n"],r["p"]) for r in map(json.loads,raw.read_text().splitlines())} if raw.exists() else set()
with tempfile.TemporaryDirectory() as temp:
    for n in (1000, 10000, 100000):
        for p in (12, 96):
            if (n,p) in done:
                continue
            command = ["node", "--expose-gc", "--max-old-space-size=10000", "tauri.cjs", str(n), str(p), "0"]
            for stage in ("SNAP_OUT", "SNAP_IN"):
                print(n, p, stage, flush=True)
                data = subprocess.check_output(command,env=dict(os.environ,SPLIT="1",**{stage:temp+"/snapshot"}),text=True)
            row = json.loads(data.strip().splitlines()[-1])
            with raw.open("a") as out:
                print(json.dumps({key:row[key] for key in ("model","n","p","f","split_ms","split_remote_ms","split_bytes")}),file=out)
