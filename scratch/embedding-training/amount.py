"""Own book by how much of each book is read: amount.py <model.pt or stock>...  4, 8, 12 and all (14 to 16) passages, five random draws.

Vectors, words (BM25 on the same passages, no title) and both, half and half. Also the share where the first book is the right one
or another of its series. Held: the 109 books never trained on; all: every book, only fair for stock and words. Scores only."""
import sys, io, contextlib
argv = sys.argv; sys.argv = ["words.py"]
with contextlib.redirect_stdout(io.StringIO()): exec(open("words.py").read())
from gpu import *
Z = [set(b["series"]) for b in B]; se = np.array([[bool(x & y) for y in Z] for x in Z]); np.fill_diagonal(se, True); PT = [[p["text"] for p in R[b["item"]]["passages"]] for b in B]; own = np.repeat(np.arange(N), [len(p) for p in PT]); at = np.concatenate([[0], np.cumsum([len(p) for p in PT])]); TK = [[collections.Counter(tok(p)) for p in x] for x in PT]
for m in argv[1:]:
    st = SentenceTransformer("bekko", device="cuda", model_kwargs={"dtype": torch.float32}); st.max_seq_length = 512
    if m != "stock": st[0].auto_model.load_state_dict(torch.load(m, map_location="cuda"))
    D = embed_gpu(st, [b["text"] for b in B], None, 24000); V = embed_gpu(st, [p[:1800] for x in PT for p in x], None, 24000)
    for k in (4, 8, 12, 99):
        acc = collections.defaultdict(list)
        for s in range(5 if k < 99 else 1):
            r = np.random.RandomState(s); J = [np.sort(r.permutation(len(x))[:k]) for x in PT]; E = np.stack([V[at[i] + j].mean(0) for i, j in enumerate(J)]); E /= np.linalg.norm(E, axis=1, keepdims=True)
            C[:] = [sum((TK[i][h] for h in j), collections.Counter()) for i, j in enumerate(J)]; ln = np.array([sum(c.values()) for c in C]); df = collections.Counter(w for c in C for w in c); av = ln.mean(); Wk = np.stack([bm(b["text"].split("\n", 1)[-1]) for b in B]); M = D @ E.T
            for n, S in (("vectors", M), ("words", Wk), ("both", z(M) + z(Wk))):
                T = S.argmax(1); ok = T == np.arange(N); sr = se[np.arange(N), T]; rk = (S > np.diag(S)[:, None]).sum(1) < 5
                for g, q in (("held", held), ("all", np.ones(N, bool))): acc[n, g].append((ok[q].mean(), rk[q].mean(), sr[q].mean()))
        print(os.path.basename(m), "passages", k if k < 99 else "all", "|", " | ".join("%s %s first %.1f five %.1f series %.1f" % (*q, *(100 * np.mean(v, 0))) for q, v in acc.items()), flush=True)
    del st; torch.cuda.empty_cache()
