"""Does a student learn description against book text from a tuned teacher?  kd_cv.py <start.pt> <teacher.pt> <seeds> <arm>...

An arm is contrast:own:old:steps, three weights and the steps. contrast: final_tune.py's loss, a description against its own
passages. own: the student copies the teacher's similarities among 40 of the training books' descriptions and 120 of their
passages. old: the same on Gutenberg books (none of data/held.json, none of the library's authors). The teacher never saw a book
of the library. Five folds of whole authors and series, inside the 436 training books of data/own-split.json; the 109 held-out
books are only there to be searched, and are neither trained on nor scored. Prints scores; keeps no model and prints no text."""
import collections, itertools, sys
from gpu import *
import torch.nn.functional as F
START, TEACH, SEEDS, ARMS = sys.argv[1], sys.argv[2], int(sys.argv[3]), [(*map(float, a.split(":")[:3]), int(a.split(":")[3])) for a in sys.argv[4:]]; KEEP = 100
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
        if d["text"] and len(d["passages"] or []) >= 8 and d["gutenberg"] not in HELD and not DROP & set(d["authors"]): OLD[d["gutenberg"]] = (d["text"], [p[:1800] for p in d["passages"][:8]])
OLD = [OLD[k] for k in sorted(OLD)]; OLD = [OLD[i] for i in np.random.RandomState(0).permutation(len(OLD))[:2500]]; print("old books", len(OLD), flush=True); vf = "vec/kd-" + os.path.basename(TEACH)[:-3] + ".npz"; guard()
if not os.path.exists(vf):
    st = load_gpu("microsoft/harrier-oss-v1-0.6b", "fp16"); st[0].auto_model.load_state_dict(torch.load(TEACH, map_location="cuda")); E = lambda t: embed_gpu(st, t, INSTRS["genre"], 16000).astype(np.float16)
    np.savez(vf, x=E(X), xn=E([nt(t) for t in X]), s=E(S), ox=E([o[0] for o in OLD]), oxn=E([nt(o[0]) for o in OLD]), os=E([p for o in OLD for p in o[1]])); del st, E; gc.collect(); torch.cuda.empty_cache(); print("teacher vectors made", flush=True)
TV = {k: torch.from_numpy(v.astype(np.float32)).cuda() for k, v in np.load(vf).items()}; assert len(TV["ox"]) == len(OLD) and len(TV["s"]) == len(S); first = np.concatenate([[0], np.cumsum([len(x) for x in PS])])
def kd(V, Q): eye = torch.eye(len(V), dtype=torch.bool, device="cuda"); Q = F.normalize(Q, dim=1); return F.kl_div(F.log_softmax((V @ V.T / 0.03).masked_fill(eye, -1e4), 1), F.softmax((Q @ Q.T / 0.03).masked_fill(eye, -1e4), 1), reduction="batchmean")
st = SentenceTransformer("bekko", device="cuda", model_kwargs={"dtype": torch.float32}); net = st[0].auto_model; W0 = torch.load(START, map_location="cpu"); y = torch.arange(40, device="cuda")
def enc(t, m): st.max_seq_length = m; q = st.preprocess(t) if hasattr(st, "preprocess") else st.tokenize(t); return F.normalize(st({k: v.cuda() if hasattr(v, "cuda") else v for k, v in q.items()})["sentence_embedding"].float(), dim=1)
def emb(t): st.max_seq_length = 512; net.eval(); return embed_gpu(st, t, None, 32000)
def rank(): D, V = emb(X), emb(S); C = np.stack([V[own == i].mean(0) for i in range(N)]); C /= np.linalg.norm(C, axis=1, keepdims=True); M = D @ C.T; return (M > M[np.arange(N), np.arange(N)][:, None]).sum(1)
net.load_state_dict(W0); r0 = rank(); G0 = torch.from_numpy(emb(GT))
[p.requires_grad_("tok_embeddings" not in n) for n, p in net.named_parameters()]; RK = {a: np.full((SEEDS, N), -1) for a in ARMS}; five = {a: [] for a in ARMS}
def train(tr, wc, wk, wo, steps, seed):
    net.load_state_dict(W0); net.train(); r = np.random.default_rng(seed); torch.manual_seed(seed); opt = torch.optim.AdamW([p for p in net.parameters() if p.requires_grad], lr=1e-4); sch = torch.optim.lr_scheduler.LinearLR(opt, 1.0, 0.05, steps)
    for _ in range(steps):
        j = r.choice(tr, 40, replace=False); full = r.random(40) < 0.5; H = [r.choice(len(PS[i]), 3, replace=False) for i in j]; m = torch.tensor([[a != b and bool(au[a] & au[b]) for b in j] for a in j], device="cuda")
        if wc or wk:
            with torch.autocast("cuda", torch.bfloat16): U = enc([X[i] if f else nt(X[i]) for i, f in zip(j, full)], 320); P = enc([PS[i][h] for i, k in zip(j, H) for h in k], 256)
            C = F.normalize(P.view(40, 3, -1).mean(1), dim=1); L = (U @ C.T / 0.05).masked_fill(m, -1e4); l = wc * (F.cross_entropy(L, y) + F.cross_entropy(L.T, y)) / 2
            if wk: l = l + wk * kd(torch.cat([U, P]), torch.cat([torch.stack([TV["x" if f else "xn"][i] for i, f in zip(j, full)]), TV["s"][[int(first[i] + h) for i, k in zip(j, H) for h in k]]]))
            l.backward()
        if wo:
            j = r.choice(len(OLD), 40, replace=False); full = r.random(40) < 0.5; H = [r.choice(8, 3, replace=False) for _ in j]
            with torch.autocast("cuda", torch.bfloat16): V = torch.cat([enc([OLD[i][0] if f else nt(OLD[i][0]) for i, f in zip(j, full)], 320), enc([OLD[i][1][h] for i, k in zip(j, H) for h in k], 256)])
            (wo * kd(V, torch.cat([torch.stack([TV["ox" if f else "oxn"][i] for i, f in zip(j, full)]), TV["os"][[int(8 * i + h) for i, k in zip(j, H) for h in k]]]))).backward()
        for k, n in (("title", 96), ("desc", 48)):
            b = r.choice(len(XP[k]), n, replace=False); y2 = torch.arange(n, device="cuda")
            with torch.autocast("cuda", torch.bfloat16): A, Q = enc([XP[k][i]["a"] for i in b], 192), enc([XP[k][i]["b"] for i in b], 192)
            M2 = A @ Q.T / 0.05; ((F.cross_entropy(M2, y2) + F.cross_entropy(M2.T, y2)) / 2).backward()
        a = r.integers(0, len(GT), 48)
        with torch.autocast("cuda", torch.bfloat16): V = enc([GT[i] for i in a], 256)
        (KEEP * (1 - (V * G0[a].cuda()).sum(1)).mean()).backward(); torch.nn.utils.clip_grad_norm_(net.parameters(), 1.0); opt.step(); sch.step(); opt.zero_grad()
t0 = time.time(); hit = lambda r, k: (r < k).astype(float)
for s in range(SEEDS):
    for k in range(5):
        for a in ARMS: train(tr0[fold[tr0] != k], *a, 10 * s + k); r = rank(); J = tr0[fold[tr0] == k]; RK[a][s, J] = r[J]; five[a].append(score(emb(ET), o)["seed5_p10"])
        J = tr0[RK[ARMS[0]][s, tr0] >= 0]; print("seed", s, "fold", k, {":".join(map(str, a)): round(100 * hit(RK[a][s, J], 1).mean(), 1) for a in ARMS}, "before", round(100 * hit(r0[J], 1).mean(), 1), "%ds" % (time.time() - t0), flush=True)
u, inv = np.unique(grp[tr0], return_inverse=True); rs = np.random.RandomState(0); cnt = np.bincount(inv)
def ci(x): t = np.bincount(inv, x); b = [(lambda q: t[q].sum() / cnt[q].sum())(rs.randint(0, len(u), len(u))) for _ in range(4000)]; return "%.1f (%.1f to %.1f)" % tuple(100 * v for v in (x.mean(), *np.percentile(b, [2.5, 97.5])))
for k in (1, 5):
    H = {a: np.mean([hit(RK[a][s, tr0], k) for s in range(SEEDS)], 0) for a in ARMS}; b0 = hit(r0[tr0], k); print("first", k, "| before", ci(b0))
    for a in ARMS: print("   ", ":".join(map(str, a)), ci(H[a]), "| change", ci(H[a] - b0), "| against the first arm", ci(H[a] - H[ARMS[0]]), "| five-book %.1f" % (100 * np.mean(five[a])))
print("KDCV-DONE")
