"""What the product's word index sees against the books' own text: names.py. Names: title, authors, narrators, series, as indexed today
(BM25, a stand-in for the product's own scoring). Descriptions' bodies as queries; vectors plus each, scaled alike. No training."""
import io, contextlib
with contextlib.redirect_stdout(io.StringIO()): exec(open("volume.py").read())
C = [collections.Counter(tok(" ".join([r["title"], r["subtitle"] or "", *r["authors"], *r["narrators"], *[s["name"] for s in r["series"]]]))) for r in R]; ln = np.array([sum(c.values()) for c in C]); df = collections.Counter(w for c in C for w in c); K = 1.2 * (.25 + .75 * ln / ln.mean()); post = collections.defaultdict(list); [post[w].append((k, n)) for k, c in enumerate(C) for w, n in c.items()]
NA = np.stack([bm(b) for b in body]) + 1e-9 * np.random.RandomState(0).rand(N, N)
for n, t in (("Bekko", "stock"), ("checkpoint", "cand3-s0")):
    V = np.load(f"vec/body-{t}.npz"); M = V["en"] @ V["content"].T
    for k, S in (("vectors", M), ("vectors + names", z(M) + z(NA)), ("vectors + text", z(M) + z(E[0])), ("vectors + names + text", z(M) + z(NA) + z(E[0]))):
        T = S.argmax(1); print(f"{n:10s} {k:24s} | 109: series {ci(SE[i, T][held] * 1.)} exact {ci((T == i)[held] * 1.)} | 545: series {ci(SE[i, T] * 1.)} exact {ci((T == i) * 1.)}")
