#!/bin/bash
# Continues own.sh: the 2,372 books at three weights, then with the LibriVox summaries and the books without one.
cd "$(dirname "$0")" || exit 1
while pgrep -f "python -u train_gpu.py --tag o-wo03" > /dev/null; do sleep 5; done
export USE_HUB_KERNELS=0 HF_HOME=$PWD/../hf HF_HUB_OFFLINE=1 OMP_NUM_THREADS=2 TOKENIZERS_PARALLELISM=true PYTORCH_CUDA_ALLOC_CONF=expandable_segments:True
t() { tag=$1; shift; [ -f "models/$tag.pt" ] || nice -n 19 ../venv-embed/bin/python -u train_gpu.py --tag "$tag" --teachers q4,h06 --n 100000 --bs 256 --lr 0.001 --epochs 10 --final --ckpt --wx 1 --wa 3 --wself 1 --drop data/drop-authors.json "$@"; echo "exit $? $tag"; }
fresh() { nice rsync -a ruthless-linux:Projects/bookclerk-embed-train/data/own_passages.jsonl data/own_part.jsonl && head -c "$(grep -abo $'\n' data/own_part.jsonl | tail -1 | cut -d: -f1)" data/own_part.jsonl > data/own_passages.jsonl && echo >> data/own_passages.jsonl; wc -l data/own_passages.jsonl; }
t o-wo1 --wo 1
t o-wo3 --wo 3
echo OWN1-DONE
fresh; B=data/pg_passages.jsonl,data/own_passages.jsonl
t o-lv-wo1 --wo 1 --own $B
t o-lv-wo1-wpp1 --wo 1 --wpp 1 --own $B
echo OWN2-DONE
