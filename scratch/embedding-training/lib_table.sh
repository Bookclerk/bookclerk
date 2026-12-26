#!/bin/bash
# Scores models-o/ on the library, on the processor, and prints the named models: lib_table.sh <tag,tag>
cd "$(dirname "$0")" || exit 1
export HF_HOME=$PWD/../hf HF_HUB_OFFLINE=1 USE_HUB_KERNELS=0 OMP_NUM_THREADS=8 CUDA_VISIBLE_DEVICES=
nice -n 19 ../venv-embed/bin/python own_cpu.py 2>&1 | grep Error; nice -n 19 ../venv-embed/bin/python lib_score.py > ../logs/lib-score.txt
python3 - "$1" <<'P'
import json,sys
for l in open("../logs/lib-score.txt"):
    t,_,j=l.partition(" ")
    if t in sys.argv[1].split(","): d=json.loads(j); print(t.ljust(18),*[f"{k}: {v}" for k,v in d.items() if k in("genre","series, nearest","own book","own book, first 5")],sep=" | ")
P
