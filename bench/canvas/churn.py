import itertools,json,os,subprocess
from pathlib import Path
os.chdir(Path(__file__).parent)
for model,p,f,history in itertools.product('ABC',[12,96],[10,50],[0,1]):
    data=json.loads(subprocess.check_output(['target/release/canvas-matrix',model,'100000',str(p),str(f)],env=dict(os.environ,CHURN=str(history),RAYON_NUM_THREADS='4')))
    print(json.dumps(dict(data,undo_enabled=history)),flush=True)
