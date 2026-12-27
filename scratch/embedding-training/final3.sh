#!/bin/bash
# The candidate: the million-book model with phrases, then the step on the owner's transcripts, three seeds, settings fixed beforehand.
cd "$(dirname "$0")" || exit 1
export USE_HUB_KERNELS=0 HF_HOME=$PWD/../hf HF_HUB_OFFLINE=1 OMP_NUM_THREADS=4 TOKENIZERS_PARALLELISM=true PYTORCH_CUDA_ALLOC_CONF=expandable_segments:True
P="nice -n 19 ../venv-embed/bin/python -u"; S=models-o/final-q4h06-phrases-1m.pt
for s in 0 1 2; do $P final_tune.py $S cand3-s$s 150 100 $s 1; done
$P phrase_test.py models/cand3-s0.pt models/cand3-s1.pt models/cand3-s2.pt
CUDA_VISIBLE_DEVICES= OMP_NUM_THREADS=8 $P ci.py stock $S models/cand3-s0.pt models/cand3-s1.pt models/cand3-s2.pt; echo FINAL3-DONE
