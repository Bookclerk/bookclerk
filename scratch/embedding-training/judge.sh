#!/bin/bash
# Judge trial on the candidates of the best teacher, once the bake-off is over.
cd "$(dirname "$0")" || exit 1
until grep -q BAKEOFF-B-DONE logs/bakeoff-b.log; do sleep 20; done
./run.sh judge.py reranker qwen-rr4 Qwen/Qwen3-Reranker-4B fp16 q4-genre
./run.sh judge.py chat gemma4-12 google/gemma-4-12B-it 4bit q4-genre
echo JUDGE-DONE
