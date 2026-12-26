"""What modern books' own text is worth: own_cv.py <start.pt> <seeds> <steps> <sizes, 0 for all, -1 for 436 old books> [weight of the anchor, 10]

Five folds with whole authors held out. The start model learns to match a library book's description to the mean of three
of its transcript passages, on 100, 200 or all books of four folds; the held-out fifth is scored against the content
vectors of all 545. An anchor on catalog descriptions keeps the rest in place. Prints scores only."""
import itertools, sys
from gpu import *
import torch.nn.functional as F
START, SEEDS, STEPS, SIZES = sys.argv[1], int(sys.argv[2]), int(sys.argv[3]), [int(x) for x in sys.argv[4].split(",")]; KEEP = float(sys.argv[5]) if len(sys.argv) > 5 else 10
src = open("lib_score.py").read(); Z = dict(globals()); exec(compile(src[:src.index('print("books"')], "lib_score.py", "exec"), Z); B, A, N, q, has, genre, series = (Z[k] for k in ("B", "A", "N", "q", "has", "genre", "series")); src = open("lib_cv.py").read(); exec(src[src.index("root = list"):src.index('print("books a fold"')])
grp = np.array([find(i) for i in range(N)]); print("books a fold", size, "author groups", len(groups), flush=True); X = [b["text"] for b in B]; R = {r["item"]: r for r in map(json.loads, open("../transcripts/library.jsonl"))}; PS = [[p["text"][:1800] for p in R[b["item"]]["passages"]] for b in B]; S = [p for x in PS for p in x]; own = np.repeat(np.arange(N), [len(x) for x in PS])
OLD = np.arange(0)
if -1 in SIZES:  # the control: as many Gutenberg books, the same steps
    import re; Y = [d for f in ("pg_passages", "own_passages") for d in map(json.loads, open(f"data/{f}.jsonl")) if d["passages"] and d["text"] and len(d["passages"]) > 3]; Y = [Y[i] for i in np.random.default_rng(3).permutation(len(Y))[:4000]]
    TX = X + [re.split(r"\W*\b(?:Summary|Introduction|Description|Dedicated proof)\b[- ](?:by|listen)", d["text"])[0] for d in Y]; TP = PS + [d["passages"] for d in Y]; num = {}; tg = np.concatenate([grp, [10000 + num.setdefault(d["authors"][0], len(num)) for d in Y]]); OLD = np.arange(N, N + len(Y))
else: TX, TP, tg = X, PS, grp
GT = [json.loads(l)["text"] for l in itertools.islice(open("data/train.jsonl"), 20000)]; o, ET = eval_books()
st = SentenceTransformer("bekko", device="cuda", model_kwargs={"dtype": torch.float32}); net = st[0].auto_model; W = {k: v.clone() for k, v in torch.load(START, map_location="cuda").items()}
def enc(T, m): st.max_seq_length = m; f = st.preprocess(T) if hasattr(st, "preprocess") else st.tokenize(T); return F.normalize(st({k: v.cuda() if hasattr(v, "cuda") else v for k, v in f.items()})["sentence_embedding"].float(), dim=1)
def emb(T): st.max_seq_length = 512; net.eval(); return embed_gpu(st, T, None, 48000)
def look(k):
    D, V = emb(X), emb(S); C = np.stack([V[own == i].mean(0) for i in range(N)]); C /= np.linalg.norm(C, axis=1, keepdims=True); M = D @ C.T; r = (M > M[np.arange(N), np.arange(N)][:, None]).sum(1); g = np.full(N, np.nan); g[q] = genre(D); s = np.full(N, np.nan); s[has] = series(D)[0]; keep = fold == k if k is not None else np.ones(N, bool)
    return {n: np.where(keep, v, np.nan) for n, v in (("own book", (r == 0) * 100.0), ("own book, first 5", (r < 5) * 100.0), ("genre", g), ("series", s))}, score(emb(ET), o)["seed5_p10"]
net.load_state_dict(W); base, b5 = look(None); G0 = torch.from_numpy(emb(GT)); names = list(base); print("before", {n: round(float(np.nanmean(v) * (1 if "own" in n else 1)), 3) for n, v in base.items()}, "five-book", b5, flush=True)
A_ = {z: {n: np.zeros(N) for n in names} for z in SIZES}; five = {z: [] for z in SIZES}; t0 = time.time()
for seed in range(SEEDS):
    for k in range(5):
        for z in SIZES:
            r = np.random.default_rng([seed, k]); tr = r.permutation(np.where(fold != k)[0]); tr = r.permutation(OLD)[:436] if z == -1 else tr[:z] if z else tr
            net.load_state_dict(W); [p.requires_grad_("tok_embeddings" not in n) for n, p in net.named_parameters()]; net.train(); opt = torch.optim.AdamW([p for p in net.parameters() if p.requires_grad], lr=1e-4); sch = torch.optim.lr_scheduler.LinearLR(opt, 1.0, 0.05, STEPS)
            for step in range(STEPS):
                j = r.choice(tr, 40, replace=False); m = torch.from_numpy((tg[j][:, None] == tg[j][None]) & ~np.eye(40, dtype=bool)).cuda()
                with torch.autocast("cuda", torch.bfloat16): U = enc([TX[i] if r.random() < 0.5 else TX[i].split("\n", 1)[-1] for i in j], 320); C = F.normalize(enc([TP[i][h] for i in j for h in r.choice(len(TP[i]), 3, replace=False)], 256).view(40, 3, -1).mean(1), dim=1)
                L = (U @ C.T / 0.05).masked_fill(m, -1e4); y = torch.arange(40, device="cuda"); ((F.cross_entropy(L, y) + F.cross_entropy(L.T, y)) / 2).backward(); a = r.integers(0, len(GT), 48)
                with torch.autocast("cuda", torch.bfloat16): V = enc([GT[i] for i in a], 256)
                (KEEP * (1 - (V * G0[a].cuda()).sum(1)).mean()).backward(); torch.nn.utils.clip_grad_norm_(net.parameters(), 1.0); opt.step(); sch.step(); opt.zero_grad()
            v, f5 = look(k); five[z].append(f5); [A_[z].__setitem__(n, A_[z][n] + np.nan_to_num(v[n]) / SEEDS) for n in names]
        print("seed", seed, "fold", k, {z: round(float(A_[z]["own book"][(fold <= k) if seed == 0 else slice(None)].mean() * SEEDS / (seed + 1)), 1) for z in SIZES}, f"{time.time() - t0:.0f}s", flush=True)
def cig(d, m):  # authors drawn again
    d, g = d[m], np.unique(grp[m], return_inverse=True)[1]; n = np.bincount(g); s = np.bincount(g, d); r = np.random.RandomState(0); b = [(lambda i: s[i].sum() / n[i].sum())(r.randint(0, len(n), len(n))) for _ in range(4000)]; return "%.1f (%.1f to %.1f)" % (d.mean(), *np.percentile(b, [2.5, 97.5]))
for n in names:
    f = 1 if "own" in n or np.nanmax(base[n]) > 1.5 else 100; m = ~np.isnan(base[n]); print(n, "| before", cig(base[n] * f, m), *[f"| {z or 'all'}: {cig(A_[z][n] * f, m)}, change {cig((A_[z][n] - base[n]) * f, m)}" for z in SIZES], *([f"| last minus one before: {cig((A_[SIZES[-1]][n] - A_[SIZES[-2]][n]) * f, m)}"] if len(SIZES) > 1 else []))
print("five-book before", b5, {z or "all": round(float(np.mean(five[z])), 4) for z in SIZES}); print("OWNCV-DONE", STEPS)
