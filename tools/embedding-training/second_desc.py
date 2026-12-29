"""Descriptions of single editions: second_desc.py <Open Library records> <Wikidata records>

Writes data/second.jsonl, pairs of two different descriptions of one work, in the form of pairs.jsonl, with the kind
"second"; every twentieth author's are held out in data/second-dev.jsonl. Writes data/first_new.jsonl: works with no
description of their own that gain one from an edition. Left out as in export.py: works and authors of the test, dev
and Wikipedia-test sets; also the authors in data/drop-authors.json."""

import collections, hashlib, itertools, json, re, sys
import pyarrow as pa, pyarrow.compute as pc
from catalog import *
from common import plain, text

OLD, WDD = sys.argv[1:3]
F = files(OLD)
n = collections.Counter()
ex = json.load(open("eval_exclude.json"))
dev = json.load(open("dev.json"))
wiki = json.load(open("wiki_ml.json"))
wq = {w["qid"] for w in wiki} | {w["qid"] for w in json.load(open("works_ml.json"))}
pq_, wk = {}, set()
for f in files(WDD):
    for r in rows(f, [8, 10, 15]).to_pylist():
        d = json.loads(r["name"])
        if r["kind"] == 10:
            pq_[d["qid"]] = r["key"]
        elif d["qid"] in wq:
            wk.add(fmt("W", r["key"]))
badA = (
    {fmt("P", olid(a)) for a in ex["authors"]}
    | {fmt("P", olid(a)) for d in dev for a in d["authors"]}
    | {fmt("P", pq_[q]) for w in wiki for q in w.get("authors", []) if q in pq_}
    | set(json.load(open("data/drop-authors.json")))
)
badW = {fmt("W", olid(w)) for w in ex["works"]} | {fmt("W", olid(d["key"])) for d in dev} | wk
badT = {t.lower() for t in ex["titles"]}
E = {}
for f in F:
    t = rows(f, [6])
    for k, v in zip(t["key"].to_pylist(), t["name"].to_pylist()):
        p = plain(json.loads(v)["text"])
        n["edition descriptions"] += 1
        if len(p) >= 50:
            E[k] = p[:1600]
print("edition descriptions of 50 characters or more", len(E), flush=True)
of = collections.defaultdict(list)
ek = pa.array(list(E), pa.string())
for i, f in enumerate(F):
    t = rows(f, [1])
    s = t.filter(pc.is_in(t["key"], ek))
    for k, v in zip(s["key"].to_pylist(), s["name"].to_pylist()):
        d = json.loads(v)
        if d.get("work"):
            of[d["work"]].append((k, d["languages"][0] if len(d["languages"]) == 1 else None))
    if i % 500 == 0:
        print("editions", i, len(of), flush=True)


def shingles(s):
    w = re.findall(r"\w+", s.lower())
    return {tuple(w[i : i + 4]) for i in range(max(1, len(w) - 3))}


P, new = [], open("data/first_new.jsonl", "w")
n["works with an edition description"] = len(of)
for i, f in enumerate(F):
    t = rows(f, [2, 5])
    D = {
        k: plain(json.loads(x)["text"])
        for k, x, c in zip(*[c.to_pylist() for c in t.select(["key", "name", "kind"]).columns])
        if c == 5
    }
    for k, v, c in zip(*[c.to_pylist() for c in t.select(["key", "name", "kind"]).columns]):
        w = fmt("W", k)
        if c != 2 or w not in of:
            continue
        d = json.loads(v)
        own = D.get(k, "")
        if not d["authors"] or not d["title"].strip():
            n["no author or title"] += 1
            continue
        if set(d["authors"]) & badA or w in badW or d["title"].lower() in badT:
            n["test, dev or library"] += 1
            continue
        X = sorted({(E[e], l) for e, l in of[w]}, key=lambda x: (-len(x[0]), x[0]))
        if len(own) < 50:
            n["works with a first description"] += 1
            n["  of 200 characters or more"] += len(X[0][0]) >= 200
            new.write(
                json.dumps(
                    {
                        "id": w,
                        "title": d["title"],
                        "authors": d["authors"],
                        "text": text(d["title"], X[0][0]),
                        "short": d["title"],
                        "wd_genres": [],
                        "subjects": d["subjects"],
                        "series": [],
                        "chars": len(X[0][0]),
                        "lang": X[0][1],
                    },
                    ensure_ascii=False,
                )
                + "\n"
            )
        A = [(own[:1600], None)] * (len(own) >= 100) + [x for x in X if len(x[0]) >= 100][:8]
        S = [shingles(a) for a, _ in A]
        k2 = 0
        for a, b in itertools.combinations(range(len(A)), 2):
            if len(S[a] & S[b]) > 0.15 * min(len(S[a]), len(S[b])):
                n["pairs too alike"] += 1
                continue
            P.append(
                {
                    "kind": "second",
                    "a": text(d["title"], A[a][0]),
                    "b": A[b][0],
                    "la": A[a][1],
                    "lb": A[b][1],
                    "work": w,
                    "g": d["authors"][0],
                }
            )
            k2 += 1
            if k2 == 3:
                break
        n["works with two different descriptions"] += k2 > 0
    if i % 500 == 0:
        print("works", i, dict(n), flush=True)
dv = lambda g: int(hashlib.sha256(("second:" + g).encode()).hexdigest()[:8], 16) % 20 == 0
for name, X in (
    ("second-dev", [p for p in P if dv(p["g"])]),
    ("second", [p for p in P if not dv(p["g"])]),
):
    open(f"data/{name}.jsonl", "w").write(
        "".join(json.dumps(p, ensure_ascii=False) + "\n" for p in X)
    )
    n[name] = len(X)
print("SECOND-DONE", json.dumps(n), flush=True)
