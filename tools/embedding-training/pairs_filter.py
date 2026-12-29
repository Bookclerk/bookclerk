"""Cleans data/pairs_raw.jsonl with stock Bekko on the processor: pairs_filter.py

Drops pairs that say the same words or that stock Bekko finds unlike (wrong language tags, omnibus editions). Splits by
author: 6% of the author groups become data/pairs-dev.jsonl. Writes data/pairs.jsonl: {"kind", "a", "b", "la", "lb", "work"}."""

import collections, hashlib, json, random, re
import numpy as np, torch
from sentence_transformers import SentenceTransformer
from common import BEKKO

torch.set_num_threads(3)
st = SentenceTransformer(BEKKO[0], revision=BEKKO[1], device="cpu")
st.max_seq_length = 192
rnd = random.Random(3)
P = []
n = collections.Counter()
norm = lambda s: " ".join(re.findall(r"\w+", s.lower()))


def like(a, b):
    x, y = set(a.split()), set(b.split())
    return len(x & y) / max(1, min(len(x), len(y)))


BIG = {
    "eng",
    "ger",
    "spa",
    "fre",
    "ita",
    "dut",
    "por",
    "rus",
    "swe",
    "dan",
    "nor",
    "fin",
    "pol",
    "cze",
    "hun",
    "tur",
    "ara",
    "chi",
    "jpn",
    "kor",
    "rum",
    "gre",
    "cat",
    "heb",
    "ukr",
    "bul",
    "hrv",
    "srp",
    "slo",
    "slv",
    "lit",
    "lav",
    "est",
    "ice",
    "ind",
    "vie",
    "hin",
    "per",
}
for l in open("data/pairs_raw.jsonl"):
    d = json.loads(l)
    g = d["authors"][0]
    for kind, X in (("title", d["titles"]), ("desc", d["descs"])):
        L = [k for k in X if k in BIG]
        L.sort(key=lambda k: k != "eng")
        C = [(p, q) for i, p in enumerate(L) for q in L[i + 1 :]]
        for p, q in rnd.sample(C, min(len(C), 3)):
            a, b = X[p], X[q]
            s = like(norm(a), norm(b))
            n[kind + " candidates"] += 1
            if s > (0.6 if kind == "title" else 0.5) or len(norm(a)) < 5 or len(norm(b)) < 5:
                n[kind + " same words"] += 1
                continue
            P.append(
                {
                    "kind": kind,
                    "a": a[:1600],
                    "b": b[:1600],
                    "la": p,
                    "lb": q,
                    "work": d["work"],
                    "g": g,
                }
            )
rnd.shuffle(P)
T = [x for x in P if x["kind"] == "title"][:150000]
P = T + [x for x in P if x["kind"] == "desc"][:40000]
print(dict(n), len(P), flush=True)
E = lambda k: st.encode(
    [x[k] for x in P], batch_size=64, normalize_embeddings=True, show_progress_bar=False
)
c = (E("a") * E("b")).sum(1)
ok = []
for x, s in zip(P, c):
    x["sim"] = round(float(s), 3)
for kind in ("title", "desc"):
    v = [x["sim"] for x in P if x["kind"] == kind]
    print(
        kind,
        len(v),
        "likeness deciles",
        np.round(np.percentile(v, range(0, 101, 10)), 2).tolist() if v else None,
    )
    Z = sorted((x for x in P if x["kind"] == kind), key=lambda x: x["sim"])
    for f in (0.05, 0.15, 0.25, 0.35, 0.5, 0.7):
        print(
            "  ",
            [
                (x["sim"], x["la"], x["a"][:60], x["lb"], x["b"][:60])
                for x in Z[int(f * len(Z)) :][:3]
            ],
        )
json.dump(P, open("data/pairs_scored.json", "w"), ensure_ascii=False)
print("SCORED", flush=True)
dv = lambda g: int(hashlib.sha256(("pairs:" + g).encode()).hexdigest()[:8], 16) % 100 < 6
Q = [x for x in P if x["sim"] >= (0.35 if x["kind"] == "title" else 0.4)]
for f, X in (
    ("pairs-dev", [x for x in Q if dv(x["g"])]),
    ("pairs", [x for x in Q if not dv(x["g"])]),
):
    open(f"data/{f}.jsonl", "w").write("".join(json.dumps(x, ensure_ascii=False) + "\n" for x in X))
    print(
        f,
        collections.Counter(x["kind"] for x in X),
        collections.Counter(tuple(sorted((x["la"], x["lb"]))) for x in X).most_common(8),
    )
