#!/bin/bash
# Which way keeps matching across languages: short runs on 100,000 books, chosen on held-out catalog pairs and dev.json.
cd "$(dirname "$0")" || exit 1
t() { tag=$1; shift; [ -f "models/$tag.pt" ] || ./run.sh train_gpu.py --tag "$tag" --teachers q4,h06 --n 100000 --bs 256 --lr 0.001 --epochs 10 "$@"; }
./run.sh train_gpu.py --tag stock-pairs --epochs 0
t s-base; t s-wa1 --wa 1; t s-wa3 --wa 3; t s-wa10 --wa 10; t s-wx03 --wx 0.3; t s-wx1 --wx 1; t s-bal --bal
echo SCREEN-DONE
