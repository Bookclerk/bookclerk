#!/bin/bash
# After extra.sh: the corpus folder with its manifest, then second descriptions on 300,000 books at two weights.
cd "$(dirname "$0")" || exit 1
until grep -q EXTRA-DONE logs/extra.log; do sleep 10; done
sleep 5; venv/bin/python bundle.py final-q4h06-best-300k final-q4h06-best-1m final-q4h06-second-1m; echo "bundle exit $?"; echo BUNDLE-DONE
for w in 1 3; do
  [ -f models/final-q4h06-second$w-300k.pt ] || ./run.sh train_gpu.py --tag final-q4h06-second$w-300k --teachers q4,h06 --n 300000 --bs 256 --lr 0.001 --epochs 10 --final $(cat final-options.txt) --ws $w
done
echo NIGHT3-DONE
