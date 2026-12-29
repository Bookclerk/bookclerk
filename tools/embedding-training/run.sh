#!/bin/bash
# Runs one step until it ends; exit code 75 means the GPU is in use by something else, so wait and try again.
cd "$(dirname "$0")" || exit 1
export HF_HOME=$PWD/hf HF_HUB_DISABLE_TELEMETRY=1 TOKENIZERS_PARALLELISM=true OMP_NUM_THREADS=2 RAYON_NUM_THREADS=2 PYTORCH_CUDA_ALLOC_CONF=expandable_segments:True
while :; do
  nice -n 19 venv/bin/python -u "$@"; c=$?
  [ $c -eq 75 ] || { echo "exit $c: $*"; exit $c; }
  sleep 300
done
