"""The right series, then the right volume, on the owner's library: volume.py. No training; prints scores only.

Vectors find the first book; its series (every book that shares a series with it, or only itself) are the candidates; words pick
the volume: BM25 of the description's body over each candidate's sampled passages, divided by the best candidate's, plus a weight
if the candidate's title stands in the body, plus a weight if the body names its number. Both weights are chosen on the 436
books of data/own-split.json that are not held out, with the right series given, and scored on the 109. The title line of a
description is left out of every word score, since it would give the volume away. German: own/german.jsonl, bodies only."""
import collections, itertools, json, math, os, re, sys
import numpy as np
B = json.load(open("vec/books.json")); N = len(B); H = set(json.load(open("data/own-split.json"))["held"]); held = np.array([b["item"] in H for b in B]); R = {r["item"]: r for r in map(json.loads, open("../transcripts/library.jsonl"))}; R = [R[b["item"]] for b in B]
Z = [set(b["series"]) for b in B]; SE = np.array([[bool(x & y) for y in Z] for x in Z]); np.fill_diagonal(SE, True); multi = SE.sum(1) > 1; body = [b["text"].split("\n", 1)[-1] for b in B]
tok = lambda t: re.findall(r"[^\W\d_]{2,}", t.lower()); C = [collections.Counter(w for p in r["passages"] for w in tok(p["text"])) for r in R]; ln = np.array([sum(c.values()) for c in C]); df = collections.Counter(w for c in C for w in c); K = 1.2 * (.25 + .75 * ln / ln.mean())
post = collections.defaultdict(list); [post[w].append((i, n)) for i, c in enumerate(C) for w, n in c.items()]
def bm(q):
    s = np.zeros(N)
    for w in set(tok(q)):
        for i, n in post.get(w, ()): s[i] += math.log(1 + (N - df[w] + .5) / (df[w] + .5)) * n * 2.2 / (n + K[i])
    return s
W1 = {w: i for i, w in enumerate("one two three four five six seven eight nine ten eleven twelve".split(), 1)}; W2 = {w: i for i, w in enumerate("first second third fourth fifth sixth seventh eighth ninth tenth eleventh twelfth".split(), 1)}; W2 |= {w + e: i for i, w in enumerate("erste zweite dritte vierte fünfte sechste siebte achte neunte zehnte".split(), 1) for e in ("", "n", "r", "s")}
NOUN = r"(?:book|volume|part|installment|instalment|novel|entry|episode|band|teil|buch|roman)"
def numbers(t):
    t = t.lower(); out = set()
    for m in re.finditer(NOUN + r"\s+#?(\d+(?:\.\d+)?|" + "|".join(W1) + r")\b|#(\d+)\b", t): v = m[1] or m[2]; out.add(float(W1.get(v, v) if v in W1 else v))
    for m in re.finditer(r"\b(" + "|".join(W2) + r")\s+(?:[\w'’-]+\s+){0,3}?" + NOUN + r"\b", t): out.add(float(W2[m[1]]))
    return out
def number(r):  # every number the book has in a series
    o = set()
    for s in r["series"]:
        m = re.fullmatch(r"\s*(\d+(?:\.\d+)?)\s*", str(s.get("sequence") or "")); o |= {float(m[1])} if m else set()
    return o
flat = lambda t: " " + " ".join(re.findall(r"\w+", t.lower())) + " "
def title(r):  # without what follows a colon or bracket, and not a title that is only the series' name
    t = flat(re.split(r"[:(\[]", r["title"])[0]); return None if len(t) < 6 or any(t == flat(s["name"]) for s in r["series"]) else t
NB, TT = [number(r) for r in R], [title(r) for r in R]
def cues(T): Q, S = [numbers(t) for t in T], [flat(t) for t in T]; return np.stack([bm(t) for t in T]), np.array([[bool(t and t in s) for t in TT] for s in S]) * 1., np.array([[bool(q & n) for n in NB] for q in Q]) * 1.
def pick(X, cand, wt, wn, i): s = X[0][i, cand]; return cand[np.argmax(s / max(s.max(), 1e-9) + wt * X[1][i, cand] + wn * X[2][i, cand])]
E = cues(body); grid = [0, .1, .2, .3, .5, 1]; tr = np.where(~held & multi)[0]
sc = {(a, b): np.mean([pick(E, np.where(SE[i])[0], a, b, i) == i for i in tr]) for a in grid for b in grid}; WT, WN = max(sc, key=lambda k: (round(sc[k], 4), -sum(k))); print("chosen on the 436: title %.1f number %.1f" % (WT, WN), "| right volume there: words %.1f, + title %.1f, + number %.1f, all %.1f" % tuple(100 * sc[k] for k in ((0, 0), (WT, 0), (0, WN), (WT, WN))), "| books with a mate", len(tr))
rs = np.random.RandomState(0); IX = {}
def ci(x): b = [x[rs.randint(0, len(x), len(x))].mean() for _ in range(2000)]; return "%.1f (%.1f to %.1f)" % tuple(100 * v for v in (x.mean(), *np.percentile(b, [2.5, 97.5])))
z = lambda S: (S - S.mean(1, keepdims=True)) / S.std(1, keepdims=True); G = {"109": held, "545": np.ones(N, bool)}; i = np.arange(N); RES = {}
def table(name, M, X, G=G):
    two = lambda F: np.array([pick(X, np.where(SE[F[k]])[0], WT, WN, k) for k in i]); inner = np.where(SE, M, -99).argmax(1); given = np.array([pick(X, np.where(SE[k])[0], WT, WN, k) for k in i]); wo = np.array([pick(X, np.where(SE[k])[0], 0, 0, k) for k in i]); T, T2 = M.argmax(1), (z(M) + z(X[0])).argmax(1)
    for g, q in G.items():
        r = {"right series first": SE[i, T], "volume, vectors alone": T == i, "volume, vectors then words": two(T) == i, "series, vectors + words": SE[i, T2], "volume, vectors + words then words": two(T2) == i}; r = {k: ci(v[q] * 1.) for k, v in r.items()}; ok = q & SE[i, T]
        r["given the right series: vectors"] = ci((T == i)[ok] * 1.); r["given the right series: words"] = ci((two(T) == i)[ok] * 1.); mm = q & multi; r["books with a mate (%d), series given: chance" % mm.sum()] = "%.1f" % (100 * (1 / SE.sum(1))[mm].mean())
        for k, v in (("vectors", inner), ("words only", wo), ("words, title, number", given)): r["same, " + k] = ci((v == i)[mm] * 1.)
        d = (two(T) == i) * 1. - (T == i); r["words' gain over vectors alone"] = ci(d[q]); RES[name, g] = r; print("\n" + name, "|", g, "books"); [print("  %-52s %s" % x) for x in r.items()]
L = lambda t, k: np.load(f"vec/{t}-{k}.npy")
for n, t in (("Bekko", "stock"), ("checkpoint", "cand3b-int8")): table(n, L(t, "description") @ L(t, "content").T, E)
if os.path.exists("vec/body-stock.npz"):
    P = {k: json.loads(l)["text"] for l in open("own/german.jsonl") for k in [json.loads(l)["item"]]}; has = np.array([b["item"] in P for b in B]); X = cues([P.get(b["item"], "") for b in B]); print("\nin German", int(has.sum()), "of the 109:", int((has & held).sum())); GG = {k: v & has for k, v in G.items()}
    for n, t in (("Bekko", "stock"), ("checkpoint", "cand3-s0")): V = np.load(f"vec/body-{t}.npz"); table(n + ", English body without title", V["en"] @ V["content"].T, E, GG); table(n + ", German body without title", V["de"] @ V["content"].T, X, GG)
json.dump({" | ".join(k): v for k, v in RES.items()}, open("volume.json", "w"), indent=1); print("VOLUME-DONE")
