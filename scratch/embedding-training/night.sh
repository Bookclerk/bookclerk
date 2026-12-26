#!/bin/bash
# After screen3.sh: the chosen setting on 300,000 books, the vectors for 1,000,000 books, and the last runs.
# final-options.txt is read just before the million-book runs, so a better setting can still be put there.
cd "$(dirname "$0")" || exit 1
until grep -q SCREEN3-DONE logs/confirm.log; do sleep 10; done
P="--bs 256 --lr 0.001 --epochs 10 --final"
t() { tag=$1; shift; [ -f "models/$tag.pt" ] || ./run.sh train_gpu.py --tag "$tag" "$@"; }
t final-q4h06-best-300k --teachers q4,h06 --n 300000 $P $(cat final-options.txt)
echo BEST-300K-DONE
./run.sh encode.py h06 microsoft/harrier-oss-v1-0.6b fp16 genre train 1000000; ./run.sh encode.py q4 Qwen/Qwen3-Embedding-4B fp16 genre train 1000000 24000
echo ENCODE-DONE
t final-q4h06-best-1m --teachers q4,h06 --n 1000000 $P $(cat final-options.txt)
t final-q4-best-1m --teachers q4 --n 1000000 $P $(cat final-options.txt)
echo PIPELINE-DONE >> logs/pipeline.log
