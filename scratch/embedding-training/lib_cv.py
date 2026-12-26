"""Does a teacher that also reads passages teach the student more? Five folds with whole authors held out, with several seeds.

The student only ever reads the description. Each held-out book is the query, all other books the candidates. Scores only."""
import sys
from gpu import *
import torch.nn.functional as F
src = open("lib_score.py").read(); exec(src[:src.index('print("books"')])
START = sys.argv[1]; X = [b["text"] for b in B]; L = lambda t, k: np.load(f"vec/{t}-{k}.npy")
TS = {k: torch.from_numpy((L("h06", k) @ L("h06", k).T + L("q4", k) @ L("q4", k).T) / 2).float().cuda() for k in ("description", "description+passages")}
# folds: books joined by any shared author stay together
root = list(range(N))
def find(i):
    while root[i] != i: i = root[i]
    return i
for i in range(N):
    for j in range(i): 
        if A[i] & A[j]: root[find(i)] = find(j)
groups = {}; [groups.setdefault(find(i), []).append(i) for i in range(N)]; fold = np.zeros(N, int); size = [0] * 5
for g in sorted(groups.values(), key=len, reverse=True): k = int(np.argmin(size)); fold[g] = k; size[k] += len(g)
print("books a fold", size, "author groups", len(groups), flush=True)
st = SentenceTransformer("bekko", device="cuda", model_kwargs={"dtype": torch.float32}); st.max_seq_length = 512; net = st[0].auto_model; W = torch.load(START, map_location="cuda")
def enc(idx): f = st.preprocess([X[i] for i in idx]) if hasattr(st, "preprocess") else st.tokenize([X[i] for i in idx]); f = {k: v.cuda() if hasattr(v, 'cuda') else v for k, v in f.items()}; return F.normalize(st(f)["sentence_embedding"].float(), dim=1)
def kl(E, T):
    m = torch.eye(len(E), dtype=torch.bool, device=E.device); a = (E @ E.T / 0.05).masked_fill(m, -1e4); b = (T / 0.03).masked_fill(m, -1e4); return F.kl_div(F.log_softmax(a, 1), F.softmax(b, 1), reduction="batchmean")
def scores(V, k):
    S = V @ V.T; g = np.full(N, np.nan); g[q] = genre(V); s = np.full(N, np.nan); s[has] = series(V)[0]; keep = fold == k; return np.where(keep, g, np.nan), np.where(keep, s, np.nan)
net.load_state_dict(W); V0 = embed_gpu(st, X, None, 24000); base = [np.nansum([scores(V0, k)[j] for k in range(5)], 0) for j in (0, 1)]
R = {a: [np.zeros(N), np.zeros(N)] for a in TS}; seeds = 5; t0 = time.time()
for seed in range(seeds):
    for k in range(5):
        for arm in TS:
            net.load_state_dict(W); [p.requires_grad_(not n.endswith("embed_tokens.weight") and "tok_embeddings" not in n and "word_embeddings" not in n) for n, p in net.named_parameters()]; net.train()
            opt = torch.optim.AdamW([p for p in net.parameters() if p.requires_grad], lr=1e-4); r = np.random.default_rng(seed); tr = np.where(fold != k)[0]
            for ep in range(8):
                p = r.permutation(tr)
                for i in range(0, len(p) - 63, 64): j = torch.from_numpy(p[i:i + 64]).cuda(); loss = kl(enc(p[i:i + 64]), TS[arm][j][:, j]); opt.zero_grad(); loss.backward(); opt.step()
            net.eval(); V = embed_gpu(st, X, None, 24000); g, s = scores(V, k); R[arm][0] += np.nan_to_num(g) / seeds; R[arm][1] += np.nan_to_num(s) / seeds
        print("seed", seed, "fold", k, f"loss {float(loss.detach()):.3f} {time.time() - t0:.0f}s", flush=True)
for j, (name, m) in enumerate((("genre", q), ("series, nearest", has))):
    print(name, "| before", ci(base[j][m]), *[f"| {a}: {ci(R[a][j][m])}, change {ci(R[a][j][m] - base[j][m])}" for a in R], "| passages minus description", ci((R["description+passages"][j] - R["description"][j])[m]))
print("CV-DONE")
