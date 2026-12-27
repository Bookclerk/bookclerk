#!/bin/bash
# After tt.sh: a 100,000-book student from the tuned teacher and Qwen3 4B, like p-wq03, then the rebuild proof's long stage.
cd "$(dirname "$0")" || exit 1
until grep -q TT-DONE logs/tt.log; do sleep 5; done; [ -f models/t-link.pt ] || { echo "no tuned teacher"; exit 1; }
head -9985 data/phrases.jsonl > data/phrases10k.jsonl
for s in "val 5120" "train 100000"; do ./run.sh encode.py h06t microsoft/harrier-oss-v1-0.6b fp16 genre $s 48000 models/t-link.pt || exit 1; done
T=p-tuned; ./run.sh train_gpu.py --tag $T --teachers q4,h06t --n 100000 --bs 256 --lr 0.001 --epochs 10 --final --wx 1 --wa 3 --wself 3 --ws 1 --wq 0.3 --phrases data/phrases10k.jsonl --drop data/drop-authors.json; echo "$T-DONE"
./run.sh phrase_test.py models/$T.pt; ./run.sh own_big.py models/$T.pt; echo TS-DONE
cd proof && ../python/cpython-3.13.18-linux-x86_64-gnu/bin/python3.13 rebuild.py 2026-12-26-ol20261130-wd20261221 --work w --stages env,train --stop-after train; echo PROOF-TRAIN-DONE
