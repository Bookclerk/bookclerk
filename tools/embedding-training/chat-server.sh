#!/bin/bash
# The chat model on llama.cpp: chat-server.sh [slots] [tokens a slot]
#
# LLAMA_DIR    folder that holds llama-server and its libraries (default: llamacpp/ in the work folder)
# CHAT_GGUF    the model file (the pinned one is named in the snapshot's SPEC.json)
# CHAT_HOST    address to listen on (default 127.0.0.1, so the text stays on this machine)
# CHAT_PORT    port (default 18080)
cd "$(dirname "$0")" || exit 1
: "${LLAMA_DIR:=$PWD/llamacpp}" "${CHAT_HOST:=127.0.0.1}" "${CHAT_PORT:=18080}"
[ -n "$CHAT_GGUF" ] || { echo "set CHAT_GGUF to the chat model's .gguf file" >&2; exit 2; }
export LD_LIBRARY_PATH="$LLAMA_DIR${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
exec nice -n 19 "$LLAMA_DIR/llama-server" -m "$CHAT_GGUF" --host "$CHAT_HOST" --port "$CHAT_PORT" -ngl 99 -np "${1:-8}" -c $(( ${1:-8} * ${2:-2048} )) -fa on --no-webui --offline
