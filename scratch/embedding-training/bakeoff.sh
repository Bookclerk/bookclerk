#!/bin/bash
# The teacher bake-off, smallest first. Each model is its own process, so one that fails is only noted.
cd "$(dirname "$0")" || exit 1
b() { ./run.sh bakeoff.py "$@"; }
b bekko hotchpotch/bekko-embedding-v1-a8m fp32
b h270 microsoft/harrier-oss-v1-270m fp32
b h06 microsoft/harrier-oss-v1-0.6b fp16
b q06 Qwen/Qwen3-Embedding-0.6B fp16
b q4 Qwen/Qwen3-Embedding-4B fp16 24000
b q8 Qwen/Qwen3-Embedding-8B 4bit 16000
b linq Linq-AI-Research/Linq-Embed-Mistral 4bit 16000
echo BAKEOFF-A-DONE
