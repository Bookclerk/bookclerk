#!/bin/bash
# Finding the right book: after the first blurbs, the larger test, then 100,000-book runs with blurbs at rising weights.
cd "$(dirname "$0")" || exit 1
while pgrep -f "llm.py blurbs" > /dev/null; do sleep 10; done
pkill -f "llama-server .*--port 18080"; sleep 5; grep -c . data/blurbs.jsonl
G="--teachers q4,h06 --n 100000 --bs 256 --lr 0.001 --epochs 10 --final $(cat final-options.txt)"
O="--own data/pg_passages.jsonl,data/own_passages.jsonl --held data/held.json --blurbs data/blurbs.jsonl"
./run.sh own_big.py stock h06 models/s-wx1-wa3-self1.pt models/final-q4h06-best-1m.pt models/final-q4h06-second-1m.pt; echo BIG1-DONE
t() { tag=$1; shift; [ -f "models/$tag.pt" ] || ./run.sh train_gpu.py --tag "$tag" $G "$@"; ./run.sh own_big.py "models/$tag.pt"; }
t b-ws1-wo03 --ws 1 --wo 0.3 $O; echo B1-DONE
t b-ws1-wo1 --ws 1 --wo 1 $O; echo B2-DONE
t b-ws2-wo2 --ws 2 --wo 2 $O; echo B3-DONE
./run.sh own_big.py q4; echo NIGHT4-DONE
