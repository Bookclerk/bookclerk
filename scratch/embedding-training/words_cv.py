"""Can word matching be trained into the vectors?  words_cv.py <start.pt> <seeds> <arm>...

An arm is own:hard:old:steps. final_tune.py's contrast on the training books is always on. own: weight of copying the fused order (the starting model's
vectors and BM25, each scaled to deviation 1 and added) of a batch's books for each description, and the other way round. hard: share
of batches made of a book and the wrong books by other authors that the fused order puts first; volumes of one series are
not pushed apart, by the owner's decision. old: weight of the contrast and the copying, half of it on such batches, on Gutenberg books (none of data/held.json or the library's authors).
Judged on the right series first, by the model alone and with word matching over the same passages added, in five folds of
whole authors and series inside the 436 training books. The 109 are neither trained on nor scored. Scores only."""
import collections, itertools, sys
from gpu import *
import torch.nn.functional as F
import math, re
S0 = int(__import__('os').environ.get('FIRST_SEED', 0))
START, SEEDS, ARMS = sys.argv[1], int(sys.argv[2]), [(*map(float, a.split(":")[:3]), int(a.split(":")[3])) for a in sys.argv[3:]]; KEEP = 100
B = json.load(open("vec/books.json")); N = len(B); sp = json.load(open("data/own-split.json")); T = set(sp["train"]); at = {b["item"]: i for i, b in enumerate(B)}; tr0 = np.array([i for i in range(N) if B[i]["item"] in T])
X = [b["text"] for b in B]; R = {r["item"]: r for r in map(json.loads, open("../transcripts/library.jsonl"))}; PS = [[p["text"][:1800] for p in R[b["item"]]["passages"]] for b in B]; S = [p for x in PS for p in x]; own = np.repeat(np.arange(N), [len(x) for x in PS]); au = [set(b["authors"]) for b in B]
root = list(range(N)); key = collections.defaultdict(list)
def f(i):
    while root[i] != i: i = root[i]
    return i
for i in tr0: [key["a" + a.lower()].append(i) for a in B[i]["authors"]]; [key["s" + s.lower()].append(i) for s in B[i]["series"]]
for v in key.values():
    for j in v[1:]: root[f(j)] = f(v[0])
g = collections.defaultdict(list); [g[f(i)].append(i) for i in tr0]; G = sorted(g.values(), key=len, reverse=True); fold = np.full(N, -1); size = [0] * 5
for x in G: k = int(np.argmin(size)); fold[x] = k; size[k] += len(x)
print("folds", size, "groups", len(G), flush=True); grp = np.array([f(i) for i in range(N)])
GT = [json.loads(l)["text"] for l in itertools.islice(open("data/train.jsonl"), 20000)]; XP = {k: [x for x in map(json.loads, open("data/pairs.jsonl")) if x["kind"] == k] for k in ("title", "desc")}; o, ET = eval_books()
nt = lambda t: t.split("\n", 1)[-1]; DROP, HELD = set(json.load(open("data/drop-authors.json"))), set(json.load(open("data/held.json"))); OLD = {}
for f in ("pg_passages", "own_passages"):
    for d in map(json.loads, open(f"data/{f}.jsonl")):
        if d["text"] and len(d["passages"] or []) >= 8 and d["gutenberg"] not in HELD and not DROP & set(d["authors"]): OLD[d["gutenberg"]] = (d["text"], [p[:1800] for p in d["passages"][:8]], set(d["authors"]))
OLD = [OLD[k] for k in sorted(OLD)]; OLD = [OLD[i] for i in np.random.RandomState(0).permutation(len(OLD))[:2500]]; print("old books", len(OLD), flush=True); guard()
tok = lambda t: re.findall(r"[^\W\d_]{2,}", t.lower())
def bm25(Q, D):
    C = [collections.Counter(tok(d)) for d in D]; ln = np.array([sum(c.values()) for c in C]); df = collections.Counter(w for c in C for w in c); K = 1.2 * (.25 + .75 * ln / ln.mean()); post = collections.defaultdict(list); [post[w].append((i, n)) for i, c in enumerate(C) for w, n in c.items()]; M = np.zeros((len(Q), len(D)), np.float32)
    for w in post: post[w] = (np.array([i for i, _ in post[w]]), np.array([n for _, n in post[w]]))
    for q, t in enumerate(Q):
        for w in set(tok(t)):
            if w in post: i, n = post[w]; M[q, i] += math.log(1 + (len(D) - df[w] + .5) / (df[w] + .5)) * n * 2.2 / (n + K[i])
    return M
WB = bm25([nt(t) for t in X], [" ".join(p) for p in PS]); OB = bm25([nt(o[0]) for o in OLD], [" ".join(o[1]) for o in OLD]); print("word scores made", flush=True)
sea = [set(b["series"]) for b in B]; SE = np.array([[bool(p & q) for q in sea] for p in sea]); np.fill_diagonal(SE, True); zz = lambda S: (S - S.mean(1, keepdims=True)) / S.std(1, keepdims=True); ZW = zz(WB)
AU = np.array([[bool(p & q) for q in au] for p in au])
def words(L, W):  # both ways
    W = torch.from_numpy(W).cuda(); f = lambda l, w: F.kl_div(F.log_softmax(l, 1), F.softmax(w, 1), reduction="batchmean"); return (f(L, W) + f(L.T, W.T)) / 2
st = SentenceTransformer("bekko", device="cuda", model_kwargs={"dtype": torch.float32}); net = st[0].auto_model; W0 = torch.load(START, map_location="cpu"); y = torch.arange(40, device="cuda")
def enc(t, m): st.max_seq_length = m; q = st.preprocess(t) if hasattr(st, "preprocess") else st.tokenize(t); return F.normalize(st({k: v.cuda() if hasattr(v, "cuda") else v for k, v in q.items()})["sentence_embedding"].float(), dim=1)
def emb(t): st.max_seq_length = 512; net.eval(); return embed_gpu(st, t, None, 32000)
def rank(): D, V = emb(X), emb(S); C = np.stack([V[own == i].mean(0) for i in range(N)]); C /= np.linalg.norm(C, axis=1, keepdims=True); M = D @ C.T; T, T2 = M.argmax(1), (zz(M) + ZW).argmax(1); k = np.arange(N); return np.stack([SE[k, T], T == k, SE[k, T2], T2 == k], 1) * 1.
net.load_state_dict(W0); r0 = rank(); cm = lambda V, k: (lambda C: C / np.linalg.norm(C, axis=1, keepdims=True))(np.stack([V[k == i].mean(0) for i in range(k.max() + 1)])); FU = (zz(emb([nt(t) for t in X]) @ cm(emb(S), own).T) + ZW).astype(np.float32); OF = (zz(emb([nt(o[0]) for o in OLD]) @ cm(emb([p for o in OLD for p in o[1]]), np.repeat(np.arange(len(OLD)), 8)).T) + zz(OB)).astype(np.float32); OA = [o[2] for o in OLD]; ON = [[int(k) for k in np.argsort(-OF[i])[:40] if k != i and not OA[i] & OA[k]][:8] for i in range(len(OLD))]; print("fused order: right book first, own %.1f old %.1f" % (100 * (FU.argmax(1) == np.arange(N))[tr0].mean(), 100 * (OF.argmax(1) == np.arange(len(OLD))).mean()), flush=True)
G0 = torch.from_numpy(emb(GT))
[p.requires_grad_("tok_embeddings" not in n) for n, p in net.named_parameters()]; RK = {a: np.full((SEEDS, N, 4), -1.) for a in ARMS}; five = {a: [] for a in ARMS}
def train(tr, wk, hard, wo, steps, seed):
    near = {i: [k for k in tr[np.argsort(-FU[i, tr])] if not AU[i, k]][:8] for i in tr}
    net.load_state_dict(W0); net.train(); r = np.random.default_rng(seed); torch.manual_seed(seed); opt = torch.optim.AdamW([p for p in net.parameters() if p.requires_grad], lr=1e-4); sch = torch.optim.lr_scheduler.LinearLR(opt, 1.0, 0.05, steps)
    for _ in range(steps):
        j = r.choice(tr, 40, replace=False)
        if r.random() < hard: j = np.array(list(dict.fromkeys([int(x) for i in j[:12] for x in (i, *r.choice(near[i], 3, replace=False))] + [int(x) for x in j[12:]]))[:40])
        m = torch.tensor(AU[np.ix_(j, j)] & ~np.eye(40, dtype=bool), device="cuda")
        with torch.autocast("cuda", torch.bfloat16): U = enc([X[i] if r.random() < 0.5 else nt(X[i]) for i in j], 320); C = F.normalize(enc([PS[i][h] for i in j for h in r.choice(len(PS[i]), 3, replace=False)], 256).view(40, 3, -1).mean(1), dim=1)
        S0 = U @ C.T / 0.05; L = S0.masked_fill(m, -1e4); l = (F.cross_entropy(L, y) + F.cross_entropy(L.T, y)) / 2
        if wk: l = l + wk * words(S0, FU[np.ix_(j, j)])
        l.backward()
        if wo:
            j = r.choice(len(OLD), 40, replace=False)
            if hard and r.random() < 0.5: j = np.array(list(dict.fromkeys([int(x) for i in j[:12] for x in (i, *r.choice(ON[i], 3, replace=False))] + [int(x) for x in j[12:]]))[:40])
            with torch.autocast("cuda", torch.bfloat16): U = enc([OLD[i][0] if r.random() < 0.5 else nt(OLD[i][0]) for i in j], 320); C = F.normalize(enc([OLD[i][1][h] for i in j for h in r.choice(8, 3, replace=False)], 256).view(40, 3, -1).mean(1), dim=1)
            S0 = U @ C.T / 0.05; (wo * ((F.cross_entropy(S0, y) + F.cross_entropy(S0.T, y)) / 2 + words(S0, OF[np.ix_(j, j)]))).backward()
        for k, n in (("title", 96), ("desc", 48)):
            b = r.choice(len(XP[k]), n, replace=False); y2 = torch.arange(n, device="cuda")
            with torch.autocast("cuda", torch.bfloat16): A, Q = enc([XP[k][i]["a"] for i in b], 192), enc([XP[k][i]["b"] for i in b], 192)
            M2 = A @ Q.T / 0.05; ((F.cross_entropy(M2, y2) + F.cross_entropy(M2.T, y2)) / 2).backward()
        a = r.integers(0, len(GT), 48)
        with torch.autocast("cuda", torch.bfloat16): V = enc([GT[i] for i in a], 256)
        (KEEP * (1 - (V * G0[a].cuda()).sum(1)).mean()).backward(); torch.nn.utils.clip_grad_norm_(net.parameters(), 1.0); opt.step(); sch.step(); opt.zero_grad()
t0 = time.time(); NM = ("right series, model alone", "exact book, model alone", "right series, with words", "exact book, with words")
for s in range(SEEDS):
    for k in range(5):
        for a in ARMS: train(tr0[fold[tr0] != k], *a, 10 * (s + S0) + k); r = rank(); J = tr0[fold[tr0] == k]; RK[a][s, J] = r[J]; five[a].append(score(emb(ET), o)["seed5_p10"])
        J = tr0[RK[ARMS[0]][s, tr0, 0] >= 0]; print("seed", s, "fold", k, "before", np.round(100 * r0[J].mean(0), 1).tolist(), {":".join(map(str, a)): np.round(100 * RK[a][s, J].mean(0), 1).tolist() for a in ARMS}, "%ds" % (time.time() - t0), flush=True)
u, inv = np.unique(grp[tr0], return_inverse=True); rs = np.random.RandomState(0); cnt = np.bincount(inv)
def ci(x): t = np.bincount(inv, x); b = [(lambda q: t[q].sum() / cnt[q].sum())(rs.randint(0, len(u), len(u))) for _ in range(4000)]; return "%.1f (%.1f to %.1f)" % tuple(100 * v for v in (x.mean(), *np.percentile(b, [2.5, 97.5])))
print("words alone: series %.1f, exact %.1f" % (100 * SE[tr0, WB[tr0].argmax(1)].mean(), 100 * (WB[tr0].argmax(1) == tr0).mean()))
for n in range(4):
    print(NM[n], "| before", ci(r0[tr0, n])); H = {a: RK[a][:, tr0, n].mean(0) for a in ARMS}
    for a in ARMS: print("   ", ":".join(map(str, a)), ci(H[a]), "| against the first arm", ci(H[a] - H[ARMS[0]]), "| five-book %.1f" % (100 * np.mean(five[a])))
np.savez(f"vec/words-cv-{S0}.npz", tr0=tr0, inv=inv, before=r0, **{":".join(map(str, a)): RK[a] for a in ARMS})
print("WORDSCV-DONE")
