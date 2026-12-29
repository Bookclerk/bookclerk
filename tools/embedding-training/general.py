"""General multilingual text for the anchor: Tatoeba sentences (CC BY 2.0 FR) and European Parliament debates.

At most 6,000 of each per language, no language above that; 5% held out. Writes data/general.jsonl and general-val.jsonl."""

import collections, io, json, random, re, tarfile

rnd = random.Random(5)
S = collections.defaultdict(list)
seen = collections.Counter()
CAP = 6000


def keep(l, t):
    seen[l] += 1
    if len(S[l]) < CAP:
        S[l].append(t)
    elif (j := rnd.randrange(seen[l])) < CAP:
        S[l][j] = t


with tarfile.open("data/general/tatoeba.tar.bz2") as z:
    for m in z:
        if m.isfile():
            for line in io.TextIOWrapper(z.extractfile(m), encoding="utf-8"):
                p = line.rstrip("\n").split("\t")
                if len(p) > 2 and len(p[2]) >= 12 and re.fullmatch("[a-z]{3}", p[1]):
                    keep("t-" + p[1], p[2])
with tarfile.open(
    "data/general/europarl.tgz"
) as z:  # one entry per session and language; read in place, nothing unpacked
    for m in z:
        q = re.search(r"txt/([a-z]{2})/[^/]+\.txt$", m.name)
        if not q or not m.isfile() or rnd.random() > 0.08:
            continue
        for para in re.split(r"<[^>]*>", z.extractfile(m).read().decode("utf-8", "replace")):
            t = " ".join(para.split())
            if 200 <= len(t):
                keep("e-" + q[1], t[: rnd.choice((300, 700, 1200))])
R = [{"src": l, "text": t} for l, v in S.items() if len(v) >= 500 for t in v]
rnd.shuffle(R)
k = len(R) // 20
for n, X in (("general-val", R[:k]), ("general", R[k:])):
    open(f"data/{n}.jsonl", "w").write("".join(json.dumps(r, ensure_ascii=False) + "\n" for r in X))
print(
    "languages",
    len({r["src"] for r in R}),
    "texts",
    len(R),
    "European Parliament",
    sum(r["src"][0] == "e" for r in R),
)
