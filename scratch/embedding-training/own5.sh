#!/bin/bash
# After own4.sh: subject tags at two low weights.
cd "$(dirname "$0")" || exit 1
until grep -q OWN4-DONE ../logs/own4.log; do sleep 20; done
command cp -f next2.py train_gpu.py
export USE_HUB_KERNELS=0 HF_HOME=$PWD/../hf HF_HUB_OFFLINE=1 OMP_NUM_THREADS=2 TOKENIZERS_PARALLELISM=true PYTORCH_CUDA_ALLOC_CONF=expandable_segments:True
t() { tag=$1; shift; [ -f "models/$tag.pt" ] || nice -n 19 ../venv-embed/bin/python -u train_gpu.py --tag "$tag" --teachers q4,h06 --n 100000 --bs 256 --lr 0.001 --epochs 10 --final --ckpt --wx 1 --wa 3 --wself 1 --drop data/drop-authors.json "$@"; echo "exit $? $tag"; }
t o-tag01 --wt2 0.1
t o-tag03 --wt2 0.3
echo OWN5-DONE
