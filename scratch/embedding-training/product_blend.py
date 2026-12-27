"""The app's own search on description queries: product_blend.py. Follows docs/internals/library-search.md and blend.rs of main, 2026-12-27.

A query is a description's body cut to 1,000 bytes at a word, since the app embeds no text over 1,024. Words: the first 32,
each worth its share of 0.9 by rarity, found as typed or as the start of a longer word, by field; stems and misspellings are
left out. The meaning side is the books' transcript vectors: a book in the app is embedded from its description, against which its own
description would find itself. "text" adds the sampled passages as a field worth 0.8. Processor only; scores only."""
import io, contextlib, os, sys, bisect
os.environ["CUDA_VISIBLE_DEVICES"] = ""
with contextlib.redirect_stdout(io.StringIO()): exec(open("volume.py").read())
import torch; from sentence_transformers import SentenceTransformer
torch.set_num_threads(4); W = lambda t: re.findall(r"[^\W_]+", t.lower().replace("'", "").replace("’", "")); COMMON = set("a an and at by for from in is of on or the to with".split())
def cut(t, n=1000): b = t.encode()[:n + 1]; return t if len(t.encode()) <= n else b.decode(errors="ignore").rsplit(" ", 1)[0]
Q = [cut(b) for b in body]; print("bodies over 1,024 bytes, which the app would not embed: %.0f of 100" % (100 * np.mean([len(b.encode()) > 1024 for b in body])))
F = {"title": ([r["title"] for r in R], 1), "authors": ([" ".join(r["authors"]) for r in R], 1), "series": ([" ".join(s["name"] for s in r["series"]) for r in R], .95), "narrators": ([" ".join(r["narrators"]) for r in R], .85), "other": ([r["subtitle"] or "" for r in R], .8), "text": ([" ".join(p["text"] for p in r["passages"]) for r in R], .8)}
IX = {}
for f, (T, w) in F.items():
    d = collections.defaultdict(set); [d[x].add(k) for k, t in enumerate(T) for x in W(t)]; IX[f] = ({x: np.array(sorted(v)) for x, v in d.items()}, sorted(d), w)
def side(q, fields):
    ws = list(dict.fromkeys(W(q)[:32])); hold = np.array([max([len(IX[f][0].get(x, ())) for f in fields] + [0]) for x in ws]); idf = np.log(1 + (N - hold + .5) / (hold + .5)); s = np.zeros(N); every = np.ones(N, bool)
    for x, v in zip(ws, .9 * idf / idf.sum()):
        b = np.zeros(N)
        for f in fields:
            d, keys, w = IX[f]
            if x in d: b[d[x]] = np.maximum(b[d[x]], w)
            if len(x) > 1:
                k = bisect.bisect_left(keys, x)
                while k < len(keys) and keys[k].startswith(x): j = d[keys[k]]; b[j] = np.maximum(b[j], .8 * w); k += 1
        s += v * b; every &= (b > 0) | (x in COMMON)
    return np.where(every, s, 0) if every.any() else s, bool(every.any())
def blend(s, ev, st):
    wt = lambda x: .4 * np.clip(x / 4, 0, 1); o = np.full(N, -1.); m = st >= 1; h = s > 0; full = s >= .99
    o[h & m] = (.6 * s * (1 if ev else s) + wt(st))[h & m]; k = h & ~m & (ev | (s >= .45)); o[k] = (.6 * s * (1 if ev else s))[k]; k = ~h & m & (st >= (2 if ev else 1)); o[k] = wt(st)[k]; o[full] = .6 * s[full] + .4; return o
NAMES = ["title", "authors", "series", "narrators", "other"]; WN_, WT_ = [side(q, NAMES) for q in Q], [side(q, NAMES + ["text"]) for q in Q]; bms = np.stack([bm(q) for q in Q])
for n, t, f in (("Bekko", "stock", None), ("checkpoint", "cand3-s0", "models/cand3-s0.pt")):
    st = SentenceTransformer("bekko", device="cpu", model_kwargs={"dtype": torch.float32}); st.max_seq_length = 512
    if f: st[0].auto_model.load_state_dict(torch.load(f, map_location="cpu"))
    D = st.encode(Q, normalize_embeddings=True, batch_size=16, show_progress_bar=False); M = D @ np.load(f"vec/body-{t}.npz")["content"].T; Zs = z(M)
    A = {"vectors alone": M, "the app today: names": np.stack([blend(*WN_[k], Zs[k]) for k in range(N)]), "the app's formula, text added": np.stack([blend(*WT_[k], Zs[k]) for k in range(N)]), "vectors + BM25 over text, half and half": Zs + z(bms)}
    for k, S in A.items():
        T = S.argmax(1); r = (S > S[i, i][:, None]).sum(1) < 5; print(f"{n:10s} {k:40s} | 109: series {ci(SE[i, T][held] * 1.)} exact {100 * (T == i)[held].mean():.1f} | 545: series {ci(SE[i, T] * 1.)} exact {ci((T == i) * 1.)} five {100 * r.mean():.1f}", flush=True)
print("queries where some book holds every word: names", sum(e for _, e in WN_), "with text", sum(e for _, e in WT_))
