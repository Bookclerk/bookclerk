#!/bin/bash
# Takes over from night.sh: after its first 1,000,000-book run, the same run with second descriptions.
cd "$(dirname "$0")" || exit 1
until [ -f models/final-q4h06-best-1m.pt ]; do pgrep -f "tag final-q4h06-best-1m" > /dev/null || { sleep 20; [ -f models/final-q4h06-best-1m.pt ] || { echo "first run ended without a model"; exit 1; }; }; sleep 5; done
while pgrep -f "^venv/bin/python -u train_gpu.py" > /dev/null; do sleep 3; done
echo FIRST-1M-DONE
[ -f models/final-q4h06-second-1m.pt ] || ./run.sh train_gpu.py --tag final-q4h06-second-1m --teachers q4,h06 --n 1000000 --bs 256 --lr 0.001 --epochs 10 --final $(cat final-options.txt) --ws 1
echo SECOND-1M-DONE
echo PIPELINE-DONE >> logs/pipeline.log
