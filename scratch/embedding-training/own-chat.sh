#!/bin/bash
# Gemma 4 E4B (Google's 4-bit file, Apache 2.0) on this machine only, for text that must not leave it: own-chat.sh [slots] [tokens a slot]
cd "$(dirname "$0")/.." || exit 1
export LD_LIBRARY_PATH=$PWD/llamacpp/llama-b13723:$PWD/llamacpp/cudart-llama-b13723-bin-ubuntu-cuda-12.8-x64
exec nice -n 19 llamacpp/llama-b13723/llama-server -m "$(ls hf/hub/models--google--gemma-4-E4B-it-qat-q4_0-gguf/snapshots/*/*it.gguf | grep -v mmproj)" --host 127.0.0.1 --port 18080 -ngl 99 -ot per_layer_token_embd=CPU -t 4 -np "${1:-3}" -c $(( ${1:-3} * ${2:-3072} )) -fa on --no-webui --offline --log-disable
