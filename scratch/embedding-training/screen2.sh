#!/bin/bash
# Keeping a series together: short runs, then back to confirm.sh, which skips what is finished.
cd "$(dirname "$0")" || exit 1
while pgrep -f "^venv/bin/python -u train_gpu.py" > /dev/null; do sleep 5; done
t() { tag=$1; shift; [ -f "models/$tag.pt" ] || ./run.sh train_gpu.py --tag "$tag" --teachers q4,h06 --n 100000 --bs 256 --lr 0.001 --epochs 10 "$@"; }
./run.sh train_gpu.py --tag stock-series --epochs 0
./run.sh train_gpu.py --tag s-wx1-series --epochs 0 --init models/s-wx1.pt
t s-wx1-group --wx 1 --group 0.5
t s-wx1-self1 --wx 1 --wself 1
t s-wx1-group-self1 --wx 1 --group 0.5 --wself 1
echo SCREEN2-DONE
setsid nohup ./confirm.sh >> logs/confirm.log 2>&1 < /dev/null &
