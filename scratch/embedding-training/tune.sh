#!/bin/bash
# Tuning runs; a run whose weights exist is skipped.
cd "$(dirname "$0")" || exit 1
t() { tag=$1; shift; [ -f "models/$tag.pt" ] || ./run.sh train_gpu.py --tag "$tag" "$@"; }
# Tuning on 100,000 books with the faster of the two good teachers; scored on the validation split and dev.json only.
for lr in 1e-4 3e-4 1e-3 2e-3; do t tune-b256-lr$lr --teachers h06 --n 100000 --epochs 3 --bs 256 --lr $lr; done
for lr in 3e-4 1e-3 2e-3; do t tune-b512-lr$lr --teachers h06 --n 100000 --epochs 3 --bs 512 --lr $lr; done
for lr in 1e-3 2e-3 4e-3; do t tune-b1024-lr$lr --teachers h06 --n 100000 --epochs 3 --bs 1024 --lr $lr; done
echo TUNE-DONE
