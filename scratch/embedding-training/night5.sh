#!/bin/bash
# Blurbs with the stronger anchor to stock; then the rest of the blurbs, phrases, and the same runs with all of them.
cd "$(dirname "$0")" || exit 1
G="--teachers q4,h06 --n 100000 --bs 256 --lr 0.001 --epochs 10 --final --wx 1 --wa 3 --drop data/drop-authors.json"
O="--own data/pg_passages.jsonl,data/own_passages.jsonl --held data/held.json --blurbs data/blurbs.jsonl"
t() { tag=$1; shift; [ -f "models/$tag.pt" ] || ./run.sh train_gpu.py --tag "$tag" $G "$@"; ./run.sh own_big.py "models/$tag.pt"; }
t c-self3-wo03 --wself 3 --ws 1 --wo 0.3 $O; echo C1-DONE
t c-self3-wo1 --wself 3 --ws 1 --wo 1 $O; echo C2-DONE
./chat-server.sh 6 1792 > logs/chat.log 2>&1 & C=$!
until curl -s -m 2 127.0.0.1:18080/health | grep -q ok; do sleep 3; kill -0 $C || exit 1; done
SEQS=6 nice -n 19 venv/bin/python -u llm.py blurbs 7000 1000 > logs/llm.log 2>&1; echo "blurbs exit $?"
SEQS=6 nice -n 19 venv/bin/python -u llm.py phrases 10000 1000 > logs/phrases.log 2>&1; echo "phrases exit $?"
kill $C; echo NIGHT5-DONE
