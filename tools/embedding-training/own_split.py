"""The permanent split of the owner's library: data/own-split.json, made once and never changed.

About a fifth of the books are held out for good, by whole authors and whole series. The groups are drawn at random with
a fixed seed, without looking at any score. No run may ever train on a held-out book's text, description or passages."""

import collections, hashlib, json, os, random, time

OUT = "data/own-split.json"
assert not os.path.exists(OUT), "the split is fixed; it is not made again"
B = json.load(open("vec/books.json"))
N = len(B)
root = list(range(N))
key = collections.defaultdict(list)
n = lambda s: " ".join(s.lower().split())


def f(i):
    while root[i] != i:
        i = root[i]
    return i


for i, b in enumerate(B):
    [key["a:" + n(a)].append(i) for a in b["authors"]]
    [key["s:" + n(s)].append(i) for s in b["series"]]
for v in key.values():
    for j in v[1:]:
        root[f(j)] = f(v[0])
G = collections.defaultdict(list)
[G[f(i)].append(i) for i in range(N)]
G = sorted(G.values(), key=lambda g: B[g[0]]["item"])
random.Random(20261227).shuffle(G)
H = []
T = round(N / 5)
for g in G:
    if len(H) + len(g) <= T:
        H += g
held = sorted(B[i]["item"] for i in H)
d = {
    "made_at": time.strftime("%Y-%m-%d", time.gmtime()),
    "rule": "whole authors and whole series; seed 20261227; held out for good, never trained on",
    "books": N,
    "held": held,
    "train": sorted({b["item"] for b in B} - set(held)),
}
d["sha256_of_held"] = hashlib.sha256("\n".join(held).encode()).hexdigest()
json.dump(d, open(OUT, "w"), indent=1)
os.chmod(OUT, 0o600)
A = lambda I: {n(a) for i in I for a in B[i]["authors"]}
S = lambda I: {n(s) for i in I for s in B[i]["series"]}
R = [i for i in range(N) if i not in set(H)]
print(
    "held",
    len(held),
    "train",
    len(d["train"]),
    "held groups",
    sum(set(g) <= set(H) for g in G),
    "of",
    len(G),
    "shared authors",
    len(A(H) & A(R)),
    "shared series",
    len(S(H) & S(R)),
)
