#!/bin/bash
# Closing the own-book gap to stock: second descriptions with one more thing each, 100,000 books.
cd "$(dirname "$0")" || exit 1
export USE_HUB_KERNELS=0 HF_HOME=$PWD/../hf HF_HUB_OFFLINE=1 OMP_NUM_THREADS=2 TOKENIZERS_PARALLELISM=true PYTORCH_CUDA_ALLOC_CONF=expandable_segments:True
t() { tag=$1; shift; [ -f "models/$tag.pt" ] || nice -n 19 ../venv-embed/bin/python -u train_gpu.py --tag "$tag" --teachers q4,h06 --n 100000 --bs 256 --lr 0.001 --epochs 10 --final --ckpt --wx 1 --wa 3 --drop data/drop-authors.json "$@"; echo "exit $? $tag"; }
t g-ws1-self3 --wself 3 --ws 1
t g-ws1-wo01 --wself 1 --ws 1 --wo 0.1 --own data/pg_passages.jsonl,data/own_passages.jsonl
t g-ws3-self3 --wself 3 --ws 3
echo GAP-DONE
