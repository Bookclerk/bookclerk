#!/bin/bash
cd "$(dirname "$0")" || exit 1
export USE_HUB_KERNELS=0 HF_HOME=$PWD/../hf HF_HUB_OFFLINE=1 OMP_NUM_THREADS=2 TOKENIZERS_PARALLELISM=true PYTORCH_CUDA_ALLOC_CONF=expandable_segments:True
P="nice -n 19 ../venv-embed/bin/python -u own_cv.py models/g-ws1-self3.pt"
$P 3 150 -1 10; echo OLD-DONE
$P 1 150 0 40; echo KEEP40-DONE
$P 1 400 0 40; echo STEPS400-DONE
