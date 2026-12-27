"""The search thread's scoring form, on description queries without the title line: share_form.py. Scores only; no training.

score = 0.5*clip(standing/8, 0, 1) + 0.5*share + 0.2*names^2, when no book's names hold every word.
share: the query's 32 rarest stems (a stem no book has is the rarest), sum of idf*tf/(tf+K) over the sum of their idf; a stem no
book has counts in the divisor with the largest idf. K = 1.2*(0.25+0.75*len/avg). standing: deviations above the mean similarity.
A query over 1,600 characters is the mean of its 1,600-character pieces. names: the app's word score of the first 32 words over
title, authors, series, narrators and subtitle, 0 to 0.9. Stems: the app's own stemmer (frostem, English), words folded as it folds.
Beside it: vectors and BM25 over the same text, each scaled to mean 0 and deviation 1, added.

A book's own description finds itself where the text holds it, so that field is also measured honestly: the second half of a
description asks, the first half stands in the text."""
import io, contextlib, os, subprocess, unicodedata
os.environ["CUDA_VISIBLE_DEVICES"] = ""
src = open("product_blend.py").read(); cutat = src.index("NAMES = ["); defs = "\n".join(l for l in src[:cutat].split("\n") if not l.startswith("Q = "))
exec(defs)
NAMES = ["title", "authors", "series", "narrators", "other"]
fold = lambda t: "".join(c for c in unicodedata.normalize("NFKD", t.lower()) if not unicodedata.combining(c)); words = lambda t: re.findall(r"[^\W_]+", re.sub("['’‘ʼ`]", "", fold(t)))
pas = [" ".join(p["text"] for p in r["passages"]) for r in R]; nam = [" ".join([r["title"], r["subtitle"] or "", *r["authors"], *r["narrators"], *[s["name"] for s in r["series"]]]) for r in R]
def halves(t):
    s = re.split(r"(?<=[.!?])\s+", t); k = 1
    while k < len(s) - 1 and len(" ".join(s[:k])) < len(t) / 2: k += 1
    return (" ".join(s[:k]), " ".join(s[k:])) if len(s) > 1 else (t[:len(t) // 2], t[len(t) // 2:])
from common import plain
whole = [plain(r["description"]["text"]) for r in R]; assert all(w[:200] == b[:200] for w, b in zip(whole, body)), [k for k, (w, b) in enumerate(zip(whole, body)) if w[:200] != b[:200]][:5]
H1, H2 = zip(*map(halves, body)); vocab = sorted({w for t in pas + nam + body + whole for w in words(t)}); ST = dict(zip(vocab, subprocess.run(["../taste-run/stem/target/release/stem"], input="\n".join(vocab), capture_output=True, text=True, check=True).stdout.split("\n"))); stems = lambda t: [ST.get(w, w) for w in words(t)]
def index(T):
    C = [collections.Counter(stems(t)) for t in T]; ln = np.array([sum(c.values()) for c in C]); df = collections.Counter(w for c in C for w in c); post = {}
    for k, c in enumerate(C):
        for w, n in c.items(): post.setdefault(w, []).append((k, n))
    return df, {w: (np.array([a for a, _ in v]), np.array([b for _, b in v], float)) for w, v in post.items()}, 1.2 * (.25 + .75 * ln / ln.mean())
idf = lambda n: math.log(1 + (N - n + .5) / (n + .5))
def both(q, ix):
    df, post, K = ix; u = sorted(set(stems(q)), key=lambda w: (df[w], w)); top = u[:32]; sh, b = np.zeros(N), np.zeros(N); div = sum(idf(df[w]) for w in top)
    for w in u:
        if w in post:
            k, n = post[w]; v = idf(df[w]) * n / (n + K[k]); b[k] += v
            if w in top: sh[k] += v
    return sh / max(div, 1e-9), b, sum(df[w] == 0 for w in top)
def pieces(t): return [t[a:a + 1600] for a in range(0, max(len(t), 1), 1600)]
def table(label, Qs, Bvec, fields):
    nm = [side(q, NAMES) for q in Qs]; print(f"\n== {label}: queries over 1,600 characters {sum(len(q) > 1600 for q in Qs)}; some book's names hold every word {sum(e for _, e in nm)}", flush=True); names = np.stack([s for s, _ in nm]); E = {}
    for f in fields: x = [both(q, IXS[f]) for q in Qs]; E[f] = (np.stack([a for a, _, _ in x]), np.stack([b for _, b, _ in x])); own = E[f][0][i, i]; print(f"   {f}: of the 32 rarest stems, no book has {np.mean([c for _, _, c in x]):.1f}; share of the right book, median {np.median(own):.2f}, best of the others {np.median(np.where(np.eye(N, dtype=bool), 0, E[f][0]).max(1)):.2f}")
    for n, t in (("Bekko", "stock"), ("checkpoint", "cand3-s0")):
        P = [pieces(q) for q in Qs]; D = MODEL[t].encode([x for p in P for x in p], normalize_embeddings=True, batch_size=16, show_progress_bar=False); at = np.cumsum([0] + [len(p) for p in P]); D = np.stack([D[a:b].mean(0) for a, b in zip(at, at[1:])]); D /= np.linalg.norm(D, axis=1, keepdims=True); M = D @ np.load(f"vec/body-{t}.npz")["content"].T; Zs = z(M)
        A = {"vectors alone": M} | {f"{a}, {f}": S for f in fields for a, S in (("half and half", Zs + z(E[f][1])), ("the search thread's form", .5 * np.clip(Zs / 8, 0, 1) + .5 * E[f][0] + .2 * names ** 2))}
        print(f"   {n}: standing of the right book, median {np.median(Zs[i, i]):.1f}, largest {Zs.max():.1f}")
        for k, S in A.items(): T = S.argmax(1); print(f"{n:10s} {k:62s} | 109: series {ci(SE[i, T][held] * 1.)} exact {ci((T == i)[held] * 1.)} | 545: series {ci(SE[i, T] * 1.)} exact {ci((T == i) * 1.)}", flush=True)
MODEL = {}
for t, f in (("stock", None), ("cand3-s0", "models/cand3-s0.pt")):
    m = SentenceTransformer("bekko", device="cpu", model_kwargs={"dtype": torch.float32}); m.max_seq_length = 512
    if f: m[0].auto_model.load_state_dict(torch.load(f, map_location="cpu"))
    MODEL[t] = m
F_ = {"passages": pas, "names + passages": [a + " " + b for a, b in zip(nam, pas)], "names + description + passages": [f"{a} {b} {c}" for a, b, c in zip(nam, whole, pas)], "names + first half + passages": [f"{a} {b} {c}" for a, b, c in zip(nam, H1, pas)]}; IXS = {k: index(v) for k, v in F_.items()}
table("descriptions in full", whole, None, ["passages", "names + passages", "names + description + passages"])
table("second halves of descriptions (cut to 1,600 characters first)", H2, None, ["passages", "names + passages", "names + first half + passages"])
print("SHARE-DONE")
