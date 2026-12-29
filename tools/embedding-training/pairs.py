"""Translation pairs from the catalog: one work with titles, or descriptions, in two languages.

pairs.py <Open Library records> <Wikidata records>. Titles come from editions that name exactly one language.
Works and authors of the test, dev and Wikipedia-test sets are left out, as in export.py; so are dev pairs, 5% by author.
Writes data/pairs_raw.jsonl: {"work","authors","titles":{lang:title},"descs":{lang:text}}; pairs_filter.py cleans them."""

import collections, glob, json, re, sys
import numpy as np, pyarrow as pa, pyarrow.compute as pc
from catalog import *
from common import plain

OLD, WDD = sys.argv[1:3]
F = files(OLD)
ex = json.load(open("eval_exclude.json"))
dev = json.load(open("dev.json"))
wiki = json.load(open("wiki_ml.json"))
wq = {w["qid"] for w in wiki} | {w["qid"] for w in json.load(open("works_ml.json"))}
pqid, wikiW = {}, set()
for f in files(WDD):
    for r in rows(f, [8, 10, 15]).to_pylist():
        d = json.loads(r["name"])
        if r["kind"] == 10:
            pqid[d["qid"]] = r["key"]
        elif d["qid"] in wq:
            wikiW.add(r["key"])
badA = (
    {fmt("P", olid(a)) for a in ex["authors"]}
    | {fmt("P", olid(a)) for d in dev for a in d["authors"]}
    | {fmt("P", pqid[q]) for w in wiki for q in w.get("authors", []) if q in pqid}
)
badW = (
    {fmt("W", olid(w)) for w in ex["works"]}
    | {fmt("W", olid(d["key"])) for d in dev}
    | {fmt("W", k) for k in wikiW}
)
badT = set(ex["titles"])
# pass 1: works whose one-language editions name two or more languages
H, L = [], []
langs = {}
for i, f in enumerate(F):
    t = rows(f, [1], ("name", "kind"))
    x = pc.extract_regex(
        t["name"], r'"work":"(?P<w>W[0-9A-Z]{26})".*"languages":\["(?P<l>[a-z]{3})"\]'
    ).combine_chunks()
    x = x.filter(pc.is_valid(x))
    w, l = x.field("w").to_numpy(zero_copy_only=False), x.field("l").to_pylist()
    H.append(np.array([hash(s) for s in w], np.int64))
    L.append(np.array([langs.setdefault(s, len(langs)) for s in l], np.int16))
    if i % 500 == 0:
        print("pass 1", i, sum(map(len, H)), flush=True)
H, L = np.concatenate(H), np.concatenate(L)
o = np.lexsort((L, H))
H, L = H[o], L[o]
two = set(H[1:][(H[1:] == H[:-1]) & (L[1:] != L[:-1])].tolist())
del H, L, o
print("works in two languages", len(two), flush=True)
# pass 2: their titles, and which edition belongs to which work and language
T = collections.defaultdict(lambda: collections.defaultdict(collections.Counter))
ED = {}
for i, f in enumerate(F):
    t = rows(f, [1])
    x = pc.struct_field(
        pc.extract_regex(t["name"], r'"work":"(?P<w>W[0-9A-Z]{26})".*"languages":\["[a-z]{3}"\]'),
        "w",
    ).to_pylist()
    keep = pa.array([w is not None and hash(w) in two and w not in badW for w in x])
    s = t.filter(keep)
    for k, v in zip(s["key"].to_pylist(), s["name"].to_pylist()):
        d = json.loads(v)
        l = d["languages"][0]
        if d["title"].strip():
            T[d["work"]][l][d["title"].strip()] += 1
            ED[k] = (d["work"], l)
    if i % 500 == 0:
        print("pass 2", i, len(T), flush=True)
# pass 3: the works' authors, and the descriptions of these editions
A, D = {}, collections.defaultdict(dict)
ids = set(T)
for i, f in enumerate(F):
    for k, v, kind in zip(
        *[c.to_pylist() for c in rows(f, [2, 6]).select(["key", "name", "kind"]).columns]
    ):
        if kind == 2:
            w = fmt("W", k)
            if w in ids:
                d = json.loads(v)
                A[w] = (d["authors"], d["title"])
        elif k in ED:
            w, l = ED[k]
            p = plain(json.loads(v)["text"])
            if len(p) >= 100 and len(p) > len(D[w].get(l, "")):
                D[w][l] = p[:1600]
    if i % 500 == 0:
        print("pass 3", i, len(A), len(D), flush=True)
n = collections.Counter()
with open("data/pairs_raw.jsonl", "w") as o:
    for w, ls in T.items():
        au, ti = A.get(w, (None, ""))
        if not au:
            n["no author"] += 1
            continue
        ts = {l: c.most_common(1)[0][0] for l, c in ls.items()}
        if set(au) & badA or ti.lower() in badT or any(t.lower() in badT for t in ts.values()):
            n["test or dev"] += 1
            continue
        if len({re.sub(r"\W+", "", t.lower()) for t in ts.values()}) < 2 and len(D[w]) < 2:
            n["same title"] += 1
            continue
        n["kept"] += 1
        n["two descriptions"] += len(D[w]) > 1
        o.write(
            json.dumps({"work": w, "authors": au, "titles": ts, "descs": D[w]}, ensure_ascii=False)
            + "\n"
        )
print("PAIRS-DONE", dict(n), flush=True)
