#!/bin/bash
# Stronger pull towards stock Bekko on the book texts, for series. Then: do Wikidata's translation pairs add anything? The best language setting with and without them, two seeds each.
cd "$(dirname "$0")" || exit 1
t() { tag=$1; shift; [ -f "models/$tag.pt" ] || ./run.sh train_gpu.py --tag "$tag" --teachers q4,h06 --n 100000 --bs 256 --lr 0.001 --epochs 10 --final --wx 1 --wa 3 "$@"; }
for w in 1 3 10; do t s-wx1-wa3-self$w --wself $w; done
echo SELF-DONE
for s in 0 1; do t s-wx1-wa3-seed$s --seed $s; t s-wx1-wa3-p629-seed$s --seed $s --pairs data/pairs-p629.jsonl; done
echo SCREEN3-DONE
