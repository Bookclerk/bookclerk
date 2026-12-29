"""Scores lib_embed.py's vectors on the owner's library, on the processor. Only scores are printed.

genre: share of the 10 nearest books by other authors that share a fine tag (a tag on at most 15% of the books).
series: how often the nearest book is of the same series, the same author allowed; near10: share of the series' other
books among the first 10. own: how often a description's nearest content vector is the same book, and within 5."""

import collections, glob, json, os, sys
import numpy as np

B = json.load(open("vec/books.json"))
N = len(B)
c = collections.Counter(t for b in B for t in set(b["tags"]))
fine = {t for t, n in c.items() if 2 <= n <= 0.15 * N}
G = [set(b["tags"]) & fine for b in B]
q = np.array([len(g) > 0 for g in G])
C = np.array([[bool(x & y) for y in G] for x in G])
A = [set(b["authors"]) for b in B]
same = np.array([[bool(x & y) for y in A] for x in A])
Z = [set(b["series"]) for b in B]
SR = np.array([[bool(x & y) for y in Z] for x in Z])
np.fill_diagonal(SR, False)
np.fill_diagonal(same, True)
has = SR.any(1)


def ci(x, r=np.random.RandomState(0)):
    m = [x[r.randint(0, len(x), len(x))].mean() for _ in range(2000)]
    return "%.1f (%.1f to %.1f)" % tuple(
        100 * v for v in (x.mean(), *np.percentile(m, [2.5, 97.5]))
    )


def genre(V, avg=None):
    S = V @ V.T if avg is None else avg
    S = np.where(same, -9, S)
    T = np.argsort(-S, 1)[:, :10]
    return np.take_along_axis(C, T, 1).mean(1)[q]


def series(V, avg=None):
    S = (V @ V.T if avg is None else avg).copy()
    np.fill_diagonal(S, -9)
    T = np.argsort(-S, 1)[:, :10]
    h = np.take_along_axis(SR, T, 1)
    return h[:, 0][has].astype(float), (h.sum(1) / np.minimum(10, SR.sum(1).clip(1)))[has]


def own(D, K):
    r = (-(D @ K.T)).argsort(1)
    p = np.argmax(r == np.arange(N)[:, None], 1)
    return (p == 0).astype(float), (p < 5).astype(float)


print(
    "books",
    N,
    "fine tags",
    len(fine),
    "with one",
    int(q.sum()),
    "chance",
    round(100 * float(C[~same].mean()), 1),
    "in a series",
    int(has.sum()),
)
L = lambda t, k: np.load(f"vec/{t}-{k}.npy")
out = {}
tags = ["stock"] + sorted(
    os.path.basename(f)[: -len("-content.npy")]
    for f in glob.glob("vec/*-content.npy")
    if not os.path.basename(f).startswith(("stock-", "h06-c"))
)
for t in tags + ["h06", "q4"]:
    D = L(t, "description")
    g = out[t] = genre(D)
    s1, s10 = series(D)
    r = {"genre": ci(g), "series, nearest": ci(s1), "series, first 10": ci(s10)}
    if os.path.exists(f"vec/{t}-content.npy"):
        a, b = own(D, L(t, "content"))
        r["own book"] = ci(a)
        r["own book, first 5"] = ci(b)
        r["genre, content vectors"] = ci(genre(L(t, "content")))
    if t not in ("stock", "h06", "q4"):
        r["genre against stock"] = ci(g - out["stock"])
    print(t, json.dumps(r))
for t in ("h06", "q4", "both"):
    S = {
        k: (
            L(t, k) @ L(t, k).T
            if t != "both"
            else (L("h06", k) @ L("h06", k).T + L("q4", k) @ L("q4", k).T) / 2
        )
        for k in ("description", "description+passages", "passages")
    }
    g0 = genre(None, S["description"])
    for k in S:
        g = genre(None, S[k])
        print(
            "teacher",
            t,
            "|",
            k,
            "| genre",
            ci(g),
            "| against description",
            ci(g - g0),
            "| series",
            ci(series(None, S[k])[0]),
        )
