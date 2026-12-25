import json, time, numpy as np, torch
from common import *
torch.set_num_threads(4); N = 6000
m = load("microsoft/harrier-oss-v1-270m"); T = [r["text"] for r in json.load(open("train.json"))][:N]
out = np.load("t-h270-train.npy", mmap_mode="r+"); todo = [i for i in range(N) if not np.abs(out[i]).sum() > 0]
todo.sort(key=lambda i: len(T[i])); t0 = time.time(); print("todo", len(todo), flush=True)
with torch.inference_mode():
    for k in range(0, len(todo), 32):
        idx = todo[k:k+32]; out[idx] = m.encode([T[j] for j in idx], prompt=INSTR, batch_size=32, normalize_embeddings=True)
        if k % 320 == 0: out.flush(); print(k, len(todo), f"{time.time()-t0:.0f}s", flush=True)
out.flush(); print("done", time.time() - t0, flush=True)
