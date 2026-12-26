#!/bin/bash
# Takes over from night5.sh: after its last run, search phrases from modern descriptions, then two runs with them.
cd "$(dirname "$0")" || exit 1
while pgrep -f "^venv/bin/python -u train_gpu.py" > /dev/null; do sleep 5; done; sleep 5
./run.sh own_big.py models/c-self3-wo1.pt; echo C2-DONE
./chat-server.sh 6 1792 > logs/chat.log 2>&1 & C=$!
until curl -s -m 2 127.0.0.1:18080/health | grep -q ok; do sleep 3; kill -0 $C || exit 1; done
SEQS=6 nice -n 19 venv/bin/python -u llm.py phrases 10000 1000 > logs/phrases.log 2>&1; echo "phrases exit $?"
kill $C; wait $C; sleep 3
./run.sh phrase_test.py stock h06 models/g-ws1-self3.pt; echo PH1-DONE
G="--teachers q4,h06 --n 100000 --bs 256 --lr 0.001 --epochs 10 --final --wx 1 --wa 3 --wself 3 --ws 1 --drop data/drop-authors.json"
[ -f models/g-ws1-self3.pt ] || exit 1
for w in 0.3 1; do T=p-wq${w/./}; [ -f models/$T.pt ] || ./run.sh train_gpu.py --tag $T $G --wq $w; ./run.sh phrase_test.py models/$T.pt; echo "$T-DONE"; done
./run.sh phrase_test.py q4; ./run.sh own_big.py q4; echo NIGHT6-DONE
