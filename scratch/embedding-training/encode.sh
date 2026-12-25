#!/bin/bash
# Teacher vectors and tuning, in the order the training runs need them; starts when the judge trial is over.
cd "$(dirname "$0")" || exit 1
until grep -q JUDGE-DONE logs/judge.log; do sleep 20; done
e() { ./run.sh encode.py "$@"; }
t() { tag=$1; shift; [ -f "models/$tag.pt" ] || ./run.sh train_gpu.py --tag "$tag" "$@"; }
Q="q4 Qwen/Qwen3-Embedding-4B fp16 genre"; H="h06 microsoft/harrier-oss-v1-0.6b fp16 genre"; S="h270 microsoft/harrier-oss-v1-270m fp32 genre"
e $H val 5120; e $Q val 5120 24000; e $H train 100000
# Tuning on 100,000 books with the faster of the two good teachers; scored on the validation split and dev.json only.
for lr in 1e-4 3e-4 1e-3; do t tune-b256-lr$lr --teachers h06 --n 100000 --epochs 3 --bs 256 --lr $lr; done
for lr in 3e-4 1e-3 2e-3; do t tune-b512-lr$lr --teachers h06 --n 100000 --epochs 3 --bs 512 --lr $lr; done
for lr in 1e-3 2e-3; do t tune-b1024-lr$lr --teachers h06 --n 100000 --epochs 3 --bs 1024 --lr $lr; done
echo TUNE-DONE
e $Q train 100000 24000; echo ENCODE-100K-DONE
e $S train 300000; e $H train 300000; e $Q train 300000 24000; echo ENCODE-300K-DONE
e $H train 1000000; e $Q train 1000000 24000; echo ENCODE-1M-DONE
