#!/bin/bash
# After own.sh, on Astraeus's card: second descriptions at two weights. The scripts it reads are taken fresh.
cd "$(dirname "$0")" || exit 1
until grep -q OWN2-DONE ../logs/own1.log; do sleep 20; done
command cp -f next/train_gpu.py train_gpu.py; command cp -f next/second*.jsonl data/
export USE_HUB_KERNELS=0 HF_HOME=$PWD/../hf HF_HUB_OFFLINE=1 OMP_NUM_THREADS=2 TOKENIZERS_PARALLELISM=true PYTORCH_CUDA_ALLOC_CONF=expandable_segments:True
r() { nice -n 19 ../venv-embed/bin/python -u train_gpu.py "$@"; echo "exit $? $2"; }
t() { tag=$1; shift; [ -f "models/$tag.pt" ] || r --tag "$tag" --teachers q4,h06 --n 100000 --bs 256 --lr 0.001 --epochs 10 --final --ckpt --wx 1 --wa 3 --wself 1 --drop data/drop-authors.json "$@"; }
r --tag second-stock --epochs 0
r --tag second-base --epochs 0 --init models-s/s-wx1-wa3-self1.pt
t o-ws03 --ws 0.3
t o-ws1 --ws 1
echo OWN3-DONE
