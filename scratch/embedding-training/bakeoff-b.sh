#!/bin/bash
# Second part: frees the disk of a scored model that is not needed again, then scores KaLM (information only).
cd "$(dirname "$0")" || exit 1
until grep -q BAKEOFF-A-DONE logs/bakeoff.log; do sleep 20; done
venv/bin/python prune.py Linq-AI-Research/Linq-Embed-Mistral
./run.sh bakeoff.py kalm tencent/KaLM-Embedding-Gemma3-12B-2511 4bit 8000
venv/bin/python prune.py tencent/KaLM-Embedding-Gemma3-12B-2511
echo BAKEOFF-B-DONE
