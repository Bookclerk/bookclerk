#!/bin/bash
# Test scores of the trial models (for the record, the choice is made), the best setting on 300,000 books,
# then the vectors for 1,000,000 books and the last runs, with the options in final-options.txt.
cd "$(dirname "$0")" || exit 1
P="--bs 256 --lr 0.001 --epochs 10 --final"
t() { tag=$1; shift; [ -f "models/$tag.pt" ] || ./run.sh train_gpu.py --tag "$tag" "$@"; }
for s in s-base s-wa1 s-wa3 s-wa10 s-wx03 s-wx1 s-bal; do grep -q "\"$s-test\"" runs.jsonl || ./run.sh train_gpu.py --tag $s-test --epochs 0 --init models/$s.pt; done
t final-q4h06-wx1-300k --teachers q4,h06 --n 300000 $P --wx 1
t final-q4h06-wx1-wa3-300k --teachers q4,h06 --n 300000 $P --wx 1 --wa 3
echo CONFIRM-DONE
./screen3.sh
./run.sh encode.py h06 microsoft/harrier-oss-v1-0.6b fp16 genre train 1000000; ./run.sh encode.py q4 Qwen/Qwen3-Embedding-4B fp16 genre train 1000000 24000
O=$(cat final-options.txt)
t final-q4h06-1m --teachers q4,h06 --n 1000000 $P $O
t final-q4-1m --teachers q4 --n 1000000 $P $O
echo PIPELINE-DONE >> logs/pipeline.log
