#!/bin/bash
# Second descriptions at three times the weight, with search phrases, against p-wq03.
cd "$(dirname "$0")" || exit 1
export USE_HUB_KERNELS=0 HF_HOME=$PWD/../hf HF_HUB_OFFLINE=1 OMP_NUM_THREADS=2 TOKENIZERS_PARALLELISM=true PYTORCH_CUDA_ALLOC_CONF=expandable_segments:True
T=p-ws3; [ -f models/$T.pt ] || nice -n 19 ../venv-embed/bin/python -u train_gpu.py --tag $T --teachers q4,h06 --n 100000 --bs 256 --lr 0.001 --epochs 10 --final --ckpt --wx 1 --wa 3 --wself 3 --ws 3 --wq 0.3 --drop data/drop-authors.json; echo "exit $?"
nice -n 19 ../venv-embed/bin/python phrase_test.py models/$T.pt; echo SOLO-DONE
