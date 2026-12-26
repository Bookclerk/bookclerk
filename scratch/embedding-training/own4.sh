#!/bin/bash
# After own3.sh: the own-text goal again, now really with the books LibriVox has a summary of, at low weights.
cd "$(dirname "$0")" || exit 1
until grep -q OWN3-DONE ../logs/own3.log; do sleep 20; done
nice rsync -a ruthless-linux:Projects/bookclerk-embed-train/data/own_passages.jsonl data/own_part.jsonl
python3 -c '
import json
n = 0
with open("data/own_passages.jsonl", "w") as o:
    for l in open("data/own_part.jsonl"):
        try: n += bool(json.loads(l)["passages"]); o.write(l)
        except ValueError: pass
print("books with passages", n); assert n > 5000' || exit 1
export USE_HUB_KERNELS=0 HF_HOME=$PWD/../hf HF_HUB_OFFLINE=1 OMP_NUM_THREADS=2 TOKENIZERS_PARALLELISM=true PYTORCH_CUDA_ALLOC_CONF=expandable_segments:True
t() { tag=$1; shift; [ -f "models/$tag.pt" ] || nice -n 19 ../venv-embed/bin/python -u train_gpu.py --tag "$tag" --teachers q4,h06 --n 100000 --bs 256 --lr 0.001 --epochs 10 --final --ckpt --wx 1 --wa 3 --wself 1 --drop data/drop-authors.json --own data/pg_passages.jsonl,data/own_passages.jsonl "$@"; echo "exit $? $tag"; }
t o-lv2-wo03 --wo 0.3
t o-lv2-wo01 --wo 0.1
echo OWN4-DONE
