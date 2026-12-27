"""Own book by plain word matching, by vectors, and by both: words.py <tag>...  (tags of vec/<tag>-description.npy, -content.npy)

A description against each book's transcript passages, on the owner's library. Words: BM25 (k1 1.2, b 0.75) over a book's
sampled passages as one text. Both: the two scores of a query, each scaled to mean 0 and deviation 1, added half and half; the
half was fixed beforehand. The title line is left out in the "no title" rows, since narrators read titles aloud. Scores only."""
import collections, json, math, re, sys
import numpy as np
B = json.load(open("vec/books.json")); N = len(B); H = set(json.load(open("data/own-split.json"))["held"]); held = np.array([b["item"] in H for b in B]); R = {r["item"]: r for r in map(json.loads, open("../transcripts/library.jsonl"))}
tok = lambda t: re.findall(r"[^\W\d_]{2,}", t.lower()); C = [collections.Counter(w for p in R[b["item"]]["passages"] for w in tok(p["text"])) for b in B]; ln = np.array([sum(c.values()) for c in C]); df = collections.Counter(w for c in C for w in c); av = ln.mean()
def bm(q):
    s = np.zeros(N)
    for w in set(tok(q)):
        if df[w]: tf = np.array([c[w] for c in C]); s += math.log(1 + (N - df[w] + .5) / (df[w] + .5)) * tf * 2.2 / (tf + 1.2 * (.25 + .75 * ln / av))
    return s
z = lambda S: (S - S.mean(1, keepdims=True)) / S.std(1, keepdims=True); rs = np.random.RandomState(0)
def ci(x): b = [x[rs.randint(0, len(x), len(x))].mean() for _ in range(2000)]; return "%.1f (%.1f to %.1f)" % tuple(100 * v for v in (x.mean(), *np.percentile(b, [2.5, 97.5])))
def show(n, S): r = (S > np.diag(S)[:, None]).sum(1); print("%-34s" % n, "| held first", ci((r[held] == 0) * 1.), "first 5", ci((r[held] < 5) * 1.), "| all first", ci((r == 0) * 1.), "first 5", ci((r < 5) * 1.), flush=True); return r
W = np.stack([bm(b["text"].split("\n", 1)[-1]) for b in B]); W1 = np.stack([bm(b["text"]) for b in B]); show("words, no title", W); show("words, with title", W1)
for t in sys.argv[1:]:
    M = np.load(f"vec/{t}-description.npy") @ np.load(f"vec/{t}-content.npy").T; show(t, M); show(t + " + words, no title", z(M) + z(W)); show(t + " + words, with title", z(M) + z(W1))
