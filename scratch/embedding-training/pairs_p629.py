"""Adds Wikidata's translation pairs to the catalog's own: pairs_p629.py <translation-pairs.jsonl> <Open Library records> <Wikidata records>

Works and authors of the test, dev and Wikipedia-test sets are left out, and so are pairs whose works or authors are in
pairs-dev.jsonl. Writes data/pairs-p629.jsonl: data/pairs.jsonl and the new pairs, in the same form."""
import collections, json, re, sys
from catalog import *
from common import plain
src, OLD, WDD = sys.argv[1:4]
T = [json.loads(l) for l in open(src)]; ids = {x for t in T for x in (t["original"], t.get("translatedWork") or "")} - {""}
ex = json.load(open("eval_exclude.json")); dev = json.load(open("dev.json")); wiki = json.load(open("wiki_ml.json")); wq = {w["qid"] for w in wiki} | {w["qid"] for w in json.load(open("works_ml.json"))}
A, pq, wk, names = collections.defaultdict(set), {}, set(), {}
for d_ in (OLD, WDD):
    for f in files(d_):
        for r in rows(f, [2, 8, 10, 15]).to_pylist():
            if r["kind"] == 2:
                w = fmt("W", r["key"])
                if w in ids: A[w] |= set(json.loads(r["name"])["authors"])
            elif d_ == WDD and r["kind"] in (8, 10, 15):
                d = json.loads(r["name"])
                if r["kind"] == 10: pq[d["qid"]] = r["key"]
                elif d["qid"] in wq: wk.add(r["key"])
badA = {fmt("P", olid(a)) for a in ex["authors"]} | {fmt("P", olid(a)) for d in dev for a in d["authors"]} | {fmt("P", pq[q]) for w in wiki for q in w.get("authors", []) if q in pq}
badW = {fmt("W", olid(w)) for w in ex["works"]} | {fmt("W", olid(d["key"])) for d in dev} | {fmt("W", k) for k in wk}; badT = {x.lower() for x in ex["titles"]}
D = [json.loads(l) for l in open("data/pairs-dev.jsonl")]; devW, devA = {d["work"] for d in D}, {d["g"] for d in D}
norm = lambda s: " ".join(re.findall(r"\w+", s.lower()))
def like(a, b): x, y = set(a.split()), set(b.split()); return len(x & y) / max(1, min(len(x), len(y)))
have = {(norm(x["a"]), norm(x["b"])) for x in map(json.loads, open("data/pairs.jsonl"))}; n = collections.Counter(); out = []
for t in T:
    w = {t["original"], t.get("translatedWork") or t["original"]}; au = set().union(*[A[x] for x in w])
    if not au: n["no known author"] += 1; continue
    if w & badW or au & badA or any(t[k].lower() in badT for k in ("originalTitle", "title")): n["test or dev"] += 1; continue
    if w & devW or au & devA: n["pair dev set"] += 1; continue
    if not t["originalLanguages"] or not t["languages"] or t["originalLanguages"][0] == t["languages"][0]: n["no two languages"] += 1; continue
    for kind, a, b, top in (("title", t["originalTitle"], t["title"], 0.6), ("desc", plain(t.get("originalDescription") or ""), plain(t.get("description") or ""), 0.5)):
        x, y = norm(a), norm(b)
        if len(x) < 5 or len(y) < 5: n[kind + " missing"] += 1; continue
        if like(x, y) > top: n[kind + " same words"] += 1; continue
        if (x, y) in have or (y, x) in have: n[kind + " already there"] += 1; continue
        n[kind + " added"] += 1; out.append({"kind": kind, "a": a[:1600], "b": b[:1600], "la": t["originalLanguages"][0], "lb": t["languages"][0], "work": t["original"], "g": sorted(au)[0]})
open("data/pairs-p629.jsonl", "w").write(open("data/pairs.jsonl").read() + "".join(json.dumps(x, ensure_ascii=False) + "\n" for x in out)); print("P629-DONE", dict(n), len(out))
