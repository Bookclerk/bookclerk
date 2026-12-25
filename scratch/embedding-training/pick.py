"""Prints the training settings with the best dev score among the runs of a tag prefix, as train_gpu.py options."""
import json, sys
R = {}
for r in map(json.loads, open("runs.jsonl")):
    if r["tag"].startswith(sys.argv[1]): R[r["tag"]] = r  # the last epoch of each run
b = max(R.values(), key=lambda r: r["dev_knn"] + r["dev_knn_128"]); print("--bs", b["bs"], "--lr", b["lr"], "--epochs", b["epochs"])
