#!/bin/bash
# The rest of the GPU phase in order. Every step can be repeated: finished vectors and runs are skipped.
cd "$(dirname "$0")" || exit 1
e() { ./run.sh encode.py "$@"; }
t() { tag=$1; shift; [ -f "models/$tag.pt" ] || ./run.sh train_gpu.py --tag "$tag" "$@"; }
Q="q4 Qwen/Qwen3-Embedding-4B fp16 genre"; H="h06 microsoft/harrier-oss-v1-0.6b fp16 genre"; S="h270 microsoft/harrier-oss-v1-270m fp32 genre"
e $Q train 100000 24000
# Epochs and rate with the best teacher; dev.json and the validation split only.
t pick-e3-lr2e-3 --teachers q4 --n 100000 --epochs 3 --bs 256 --lr 2e-3
t pick-e3-lr3e-3 --teachers q4 --n 100000 --epochs 3 --bs 256 --lr 3e-3
t pick-e10-lr1e-3 --teachers q4 --n 100000 --epochs 10 --bs 256 --lr 1e-3
t pick-e10-lr2e-3 --teachers q4 --n 100000 --epochs 10 --bs 256 --lr 2e-3
P=$(venv/bin/python pick.py pick-); echo "PICKED $P"
t final-q4-100k --teachers q4 --n 100000 $P --final
e $S train 300000; e $H train 300000; e $Q train 300000 24000
t final-q4-300k --teachers q4 --n 300000 $P --final
t final-q4-300k-seed1 --teachers q4 --n 300000 $P --final --seed 1
t final-h270-300k --teachers h270 --n 300000 $P --final
t final-h06-300k --teachers h06 --n 300000 $P --final
t final-q4h06-300k --teachers q4,h06 --n 300000 $P --final
t final-q4-genre05-300k --teachers q4 --n 300000 $P --final --wg 0.05
t final-q4-genre20-300k --teachers q4 --n 300000 $P --final --wg 0.2
echo RUNS-300K-DONE
e $H train 1000000; e $Q train 1000000 24000
t final-q4-1m --teachers q4 --n 1000000 $P --final
t final-q4h06-1m --teachers q4,h06 --n 1000000 $P --final
echo PIPELINE-DONE
