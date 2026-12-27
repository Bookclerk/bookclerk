#!/bin/bash
# After night6.sh: phrases for 50,000 more books, then one million-book run with the settings in final-options2.txt.
cd "$(dirname "$0")" || exit 1
until grep -q NIGHT6-DONE logs/night6.log; do sleep 5; done; sleep 5
./chat-server.sh 6 1792 > logs/chat.log 2>&1 & C=$!
until curl -s -m 2 127.0.0.1:18080/health | grep -q ok; do sleep 3; kill -0 $C || exit 1; done
SEQS=6 nice -n 19 venv/bin/python -u llm.py phrases 60000 0 > logs/phrases2.log 2>&1; echo "phrases exit $?"
kill $C; wait $C; sleep 3; echo PHRASES2-DONE
until [ -f final-options2.txt ]; do sleep 10; done
T=final-q4h06-phrases-1m; [ -f models/$T.pt ] || ./run.sh train_gpu.py --tag $T --teachers q4,h06 --n 1000000 --bs 256 --lr 0.001 --epochs 10 --final $(cat final-options2.txt)
./run.sh phrase_test.py models/$T.pt; ./run.sh own_big.py models/$T.pt; echo NIGHT7-DONE
