#!/bin/bash
# rebuild.py --regenerate phrases: writes data/phrases.jsonl anew with the pinned chat model.
# Needs the variables of chat-server.sh and a card with 12 GB of memory.
cd "$(dirname "$0")" || exit 1
: "${CHAT_HOST:=127.0.0.1}" "${CHAT_PORT:=18080}"
command mv -f data/phrases.jsonl "data/phrases.before-$(date +%s).jsonl" 2>/dev/null
./chat-server.sh 6 1792 > logs/chat.log 2>&1 & C=$!
until curl -s -m 2 "$CHAT_HOST:$CHAT_PORT/health" | grep -q ok; do sleep 3; kill -0 $C || exit 1; done
SEQS=6 "$1" -u llm.py phrases 60000 0; r=$?; kill $C; wait $C; exit $r
