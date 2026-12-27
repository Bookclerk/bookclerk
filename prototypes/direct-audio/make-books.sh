#!/usr/bin/env bash
# Makes 90 minutes of a gently pulsing tone whose pitch steps every minute.
set -euo pipefail
cd "$(dirname "$0")"
mkdir -p books
tone='aevalsrc=0.15*sin(2*PI*(220+20*mod(floor(t/60)\,12))*t)*(0.6+0.4*sin(2*PI*t)):s=44100:d=5400'
ffmpeg -loglevel error -y -f lavfi -i "$tone" -ac 1 -b:a 64k books/tone.mp3 &
ffmpeg -loglevel error -y -f lavfi -i "$tone" -ac 1 -c:a aac -b:a 128k books/tone.m4b &
wait
