#!/bin/bash
# The modern-text step from models that start higher on genre.
cd "$(dirname "$0")" || exit 1
until grep -q STEPS400-DONE ../logs/cv2.log; do sleep 5; done
export USE_HUB_KERNELS=0 HF_HOME=$PWD/../hf HF_HUB_OFFLINE=1 OMP_NUM_THREADS=2 TOKENIZERS_PARALLELISM=true PYTORCH_CUDA_ALLOC_CONF=expandable_segments:True
P="nice -n 19 ../venv-embed/bin/python -u own_cv.py"
$P models-o/final-q4h06-second-1m.pt 1 150 0 40; echo FROM1M-DONE
$P models-o/final-q4h06-second-1m.pt 1 400 0 40; echo FROM1M400-DONE
