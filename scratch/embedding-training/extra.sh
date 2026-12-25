#!/bin/bash
# After the pipeline: the runs that ran out of memory the first time.
cd "$(dirname "$0")" || exit 1
until grep -q PIPELINE-DONE logs/pipeline.log; do sleep 60; done
t() { tag=$1; shift; [ -f "models/$tag.pt" ] || ./run.sh train_gpu.py --tag "$tag" "$@"; }
./run.sh fulltext.py final-q4-300k "description|description, passage pair"
t final-q4-genre05-300k --teachers q4 --n 300000 --bs 256 --lr 0.001 --epochs 10 --final --wg 0.05
t final-q4-genre20-300k --teachers q4 --n 300000 --bs 256 --lr 0.001 --epochs 10 --final --wg 0.2
echo EXTRA-DONE
