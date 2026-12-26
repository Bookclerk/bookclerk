"""Held-out search phrases: phrase_test.py <model.pt, stock, h06 or q4>...  Appends to phrase_test.jsonl.

data/phrases-dev.jsonl holds phrases written for validation books, whose authors no run trains on. How often the book a
phrase was written for comes first, and in the first ten, of all 30,000 or so validation books. Intervals over books."""
import sys
from gpu import *
P = [json.loads(l) for l in open("data/phrases-dev.jsonl")]; V = [json.loads(l) for l in open("data/val.jsonl")]; at = {d["id"]: i for i, d in enumerate(V)}; Q = [(at[d["work"]], p) for d in P for p in d["phrases"]]; bk = np.array([i for i, _ in Q])
for m in sys.argv[1:]:
    if m in ("h06", "q4"): st = load_gpu({"h06": "microsoft/harrier-oss-v1-0.6b", "q4": "Qwen/Qwen3-Embedding-4B"}[m]); bud = 24000; pr = "Instruct: Given a search phrase, find the books it describes\nQuery: "
    else:
        st = load_gpu(BEKKO[0], "fp32", BEKKO[1]); pr, bud = None, 64000
        if m != "stock": st[0].auto_model.load_state_dict(torch.load(m, map_location="cuda"))
    C = embed_gpu(st, [d["text"] for d in V], None, bud); E = embed_gpu(st, [p for _, p in Q], pr, bud); S = E @ C.T; r = (S > S[np.arange(len(Q)), bk][:, None]).sum(1); u, j = np.unique(bk, return_inverse=True); n = np.bincount(j); rs = np.random.RandomState(0); out = {"model": os.path.basename(m).removesuffix(".pt"), "phrases": len(Q), "books": len(u), "pool": len(V)}
    for k in (1, 10): s = np.bincount(j, (r < k).astype(float)); b = [(lambda q: s[q].sum() / n[q].sum())(rs.randint(0, len(u), len(u))) for _ in range(2000)]; out[f"first {k}"] = "%.1f (%.1f to %.1f)" % tuple(100 * v for v in ((r < k).mean(), *np.percentile(b, [2.5, 97.5])))
    open("phrase_test.jsonl", "a").write(json.dumps(out) + "\n"); print(json.dumps(out), flush=True); del st; gc.collect(); torch.cuda.empty_cache()
