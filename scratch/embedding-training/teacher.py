import sys, json, time, numpy as np, torch
from common import *
torch.set_num_threads(4)
name, tag, split, prompt = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4].replace("\\n", "\n")
m = load(name)
if split == "eval": o, T = eval_books()
else: T = [r["text"] for r in json.load(open(f"{split}.json"))]
out = np.lib.format.open_memmap(f"t-{tag}-{split}.npy", "w+", np.float16, (len(T), m.get_sentence_embedding_dimension()))
order = np.argsort([-len(t) for t in T]); t0 = time.time()
with torch.inference_mode():
    for i in range(0, len(T), 16):
        idx = order[i:i+16]; out[idx] = m.encode([T[j] for j in idx], prompt=prompt, batch_size=16, normalize_embeddings=True)
        if i % 800 == 0: print(i, len(T), f"{time.time()-t0:.0f}s", flush=True)
out.flush()
if split == "eval": print(tag, score(np.array(out, dtype=np.float32), o))
print("done", time.time() - t0)
