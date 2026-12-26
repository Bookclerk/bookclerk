#!/bin/bash
# The chat model (Gemma 4 12B, Google's 4-bit file, Apache 2.0) on llama.cpp, on this machine only: chat-server.sh [slots] [tokens a slot]
cd "$(dirname "$0")" || exit 1
export LD_LIBRARY_PATH=$PWD/llamacpp/llama-b13723:$PWD/llamacpp/cudart-llama-b13723-bin-ubuntu-cuda-12.8-x64
exec nice -n 19 llamacpp/llama-b13723/llama-server -m "$(ls hf/hub/models--google--gemma-4-12B-it-qat-q4_0-gguf/snapshots/*/*.gguf)" --host 127.0.0.1 --port 18080 -ngl 99 -np "${1:-8}" -c $(( ${1:-8} * ${2:-2048} )) -fa on --no-webui --offline
