"""The larger own-book test: own_big.py <model.pt, models/t-*.pt, stock, h06 or q4>...   Needs the GPU; appends to own_big.jsonl.

A held-out Gutenberg book's description, without its title, against the mean passage vector of every held-out book; the
same for the blurbs the chat model wrote, against the passages it did not see. No book by the same author counts as
wrong or right. 95% intervals over authors drawn again."""
import re, sys
from gpu import *
H = set(json.load(open("data/held.json"))); X = {d["gutenberg"]: d for f in ("data/pg_passages.jsonl", "data/own_passages.jsonl") for d in map(json.loads, open(f)) if d["passages"] and d["gutenberg"] in H}
if os.path.exists("data/own_big_ids.json"): X = {g: X[g] for g in json.load(open("data/own_big_ids.json"))}  # the same books for every model
else: json.dump(list(X), open("data/own_big_ids.json", "w"))
X = list(X.values()); at = {d["gutenberg"]: i for i, d in enumerate(X)}; B = [b for b in map(json.loads, open("data/blurbs.jsonl")) if b["gutenberg"] in at] if os.path.exists("data/blurbs.jsonl") else []
cut = lambda t: re.split(r"\W*\b(?:Summary|Introduction|Description|Dedicated proof)\b[- ](?:by|listen)", t.split("\n", 1)[-1])[0]
D = [(i, cut(d["text"])) for i, d in enumerate(X) if d["text"] and len(cut(d["text"])) > 100]; P = [p for d in X for p in d["passages"]]; o = np.repeat(np.arange(len(X)), [len(d["passages"]) for d in X]); odd = np.concatenate([np.arange(len(d["passages"])) % 2 == 1 for d in X])
au = {}; [au.setdefault(a, len(au)) for d in X for a in d["authors"]]; A = np.zeros((len(X), len(au)), bool); [A.__setitem__((i, au[a]), True) for i, d in enumerate(X) for a in d["authors"]]
def mean(V, k): C = np.zeros((len(X), V.shape[1]), np.float32); np.add.at(C, o[k], V[k]); return C / np.linalg.norm(C, axis=1, keepdims=True)
def hits(Q, own, C):
    own = np.array(own); S = Q @ C.T; own_s = S[np.arange(len(own)), own].copy(); S[(A[own].astype(np.float32) @ A.T.astype(np.float32)) > 0] = -9; r = (S > own_s[:, None]).sum(1); g = np.array([X[i]["authors"][0] for i in own]); u, j = np.unique(g, return_inverse=True); n = np.bincount(j); rs = np.random.RandomState(0); out = {}
    for k, h in (("first", r == 0), ("first 5", r < 5)):
        s = np.bincount(j, h.astype(float)); b = [(lambda q: s[q].sum() / n[q].sum())(rs.randint(0, len(u), len(u))) for _ in range(2000)]; out[k] = "%.1f (%.1f to %.1f)" % tuple(100 * v for v in (h.mean(), *np.percentile(b, [2.5, 97.5])))
    return out
for m in sys.argv[1:]:
    if m in ("h06", "q4"): st = load_gpu({"h06": "microsoft/harrier-oss-v1-0.6b", "q4": "Qwen/Qwen3-Embedding-4B"}[m]); pr, bud = INSTRS["genre"], 24000
    elif os.path.basename(m).startswith("t-"): st = load_gpu("microsoft/harrier-oss-v1-0.6b"); st[0].auto_model.load_state_dict(torch.load(m, map_location="cuda")); pr, bud = INSTRS["genre"], 24000  # a tuned teacher
    else:
        st = load_gpu(BEKKO[0], "fp32", BEKKO[1]); pr, bud = None, 64000
        if m != "stock": st[0].auto_model.load_state_dict(torch.load(m, map_location="cuda"))
    E = lambda T: embed_gpu(st, T, pr, bud); V = E(P); r = {"model": os.path.basename(m).removesuffix(".pt"), "books": len(X), "descriptions": len(D), "description": hits(E([t for _, t in D]), [i for i, _ in D], mean(V, np.ones(len(o), bool)))}
    if B: C = mean(V, odd); r |= {"blurbs": len(B), "blurb": hits(E([b["blurb"] for b in B]), [at[b["gutenberg"]] for b in B], C), "one sentence": hits(E([b["line"] for b in B]), [at[b["gutenberg"]] for b in B], C)}
    open("own_big.jsonl", "a").write(json.dumps(r) + "\n"); print(json.dumps(r), flush=True); del st; gc.collect(); torch.cuda.empty_cache()
print("BIG-DONE", flush=True)
