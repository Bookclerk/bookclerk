"""Training export and counts from the catalog's record files (read only).

Usage: export.py <Open Library records folder> <Wikidata records folder> <out folder> [files to read, for a test]

Joins as tools/catalog/records.ts does: kinds 2 work, 5 description, 8 facts about the work, 15 facts by
way of an edition (lowest Wikidata id), 13 plot, 10 facts about a person, 1 edition (its languages).
Catalog ids of Open Library keys are derived as ids.ts derives them. Writes counts.json, train.jsonl, val.jsonl."""

import collections, glob, hashlib, json, os, random, re, sys
import pyarrow as pa, pyarrow.compute as pc, pyarrow.parquet as pq
from common import text, plain

OLD, WDD, OUT = sys.argv[1:4]
LIM = int(sys.argv[4]) if len(sys.argv) > 4 else None
os.makedirs(OUT, exist_ok=True)
pa.set_cpu_count(2)
from catalog import *
from catalog import files as all_files


def files(d):
    return all_files(d, LIM)


# Wikidata and Wikipedia layer
facts, via, plots, pqid = {}, {}, {}, {}
for f in files(WDD):
    for r in rows(f, [8, 10, 13, 15]).to_pylist():
        d = json.loads(r["name"])
        k = r["key"]
        if r["kind"] == 8:
            facts[k] = d
        elif r["kind"] == 15:
            if k not in via or int(d["qid"][1:]) < int(via[k]["qid"][1:]):
                via[k] = d
        elif r["kind"] == 13:
            plots[k] = d.get("text") or d.get("plot", {}).get("text", "")
        else:
            pqid[d["qid"]] = k
for k, d in via.items():
    facts.setdefault(k, d)
ex = json.load(open("eval_exclude.json"))
dev = json.load(open("dev.json"))
wiki = json.load(open("wiki_ml.json"))
badA = {fmt("P", olid(a)) for a in ex["authors"]} | {
    fmt("P", olid(a)) for d in dev for a in d["authors"]
}
wikiA = {fmt("P", pqid[q]) for w in wiki for q in w.get("authors", []) if q in pqid}
badW = {olid(w) for w in ex["works"]} | {olid(d["key"]) for d in dev}
wikiW = {k for k, d in facts.items() if d["qid"] in {w["qid"] for w in wiki}}
badT = set(ex["titles"])
print(
    "facts",
    len(facts),
    "plots",
    len(plots),
    "people",
    len(pqid),
    "wiki authors found",
    len(wikiA),
    "wiki works found",
    len(wikiW),
    flush=True,
)
# Open Library works and descriptions
n = collections.Counter()
band = collections.Counter()
W = {}
BANDS = [
    (1, 49),
    (50, 149),
    (150, 199),
    (200, 499),
    (500, 999),
    (1000, 1599),
    (1600, 3999),
    (4000, 10**9),
]
for i, f in enumerate(files(OLD)):
    t = rows(f, [2, 5])
    D = t.filter(pc.equal(t["kind"], 5))
    K = t.filter(pc.equal(t["kind"], 2))
    n["works"] += K.num_rows
    desc = {k: json.loads(x)["text"] for k, x in zip(D["key"].to_pylist(), D["name"].to_pylist())}
    want = pa.array(list(desc.keys() | facts.keys()), pa.string())
    for k, x in zip(
        *[
            c.to_pylist()
            for c in (lambda s: (s["key"], s["name"]))(K.filter(pc.is_in(K["key"], want)))
        ]
    ):
        d = json.loads(x)
        p = plain(desc.get(k, ""))
        wd = facts.get(k)
        gs = [g["label"] for g in (wd or {}).get("genres", []) if g.get("label")]
        ss = [s.get("id") or s.get("qid") for s in (wd or {}).get("series", [])]
        n["wd_facts"] += wd is not None
        n["wd_genres"] += bool(gs)
        n["series"] += bool(ss)
        n["plot"] += k in plots
        if not p:
            n["empty_description"] += k in desc
            continue
        n["described"] += 1
        n["described_wd_genres"] += bool(gs)
        n["described_series"] += bool(ss)
        n["described_plot"] += k in plots
        n["described_subjects"] += bool(d["subjects"])
        band[next(f"{a}-{b}" if b < 10**9 else f"{a}+" for a, b in BANDS if a <= len(p) <= b)] += 1
        n["described_no_author"] += not d["authors"]
        if len(p) < 50 or not d["title"].strip():
            n["drop_short_or_untitled"] += 1
            continue
        if not d["authors"]:
            n["drop_no_author"] += 1
            continue
        if set(d["authors"]) & badA or k in badW or d["title"].lower() in badT:
            n["drop_test_or_dev"] += 1
            continue
        if set(d["authors"]) & wikiA or k in wikiW:
            n["drop_wikipedia_test"] += 1
            continue
        W[k] = {
            "id": fmt("W", k),
            "title": d["title"],
            "authors": d["authors"],
            "text": text(d["title"], p),
            "short": d["title"],
            "wd_genres": gs,
            "subjects": d["subjects"],
            "series": [s for s in ss if s],
            "chars": len(p),
            **({"plot": plain(plots[k])[:1600]} if k in plots else {}),
        }
        n["usable"] += 1
    if i % 200 == 0:
        print("works", i, dict(n), flush=True)
# languages, by the editions of each usable work
ids = {r["id"]: k for k, r in W.items()}
want = pa.array(list(ids), pa.string())
lang = collections.defaultdict(collections.Counter)
for i, f in enumerate(files(OLD)):
    t = rows(f, [1])
    x = pc.struct_field(pc.extract_regex(t["name"], r'"work":"(?P<w>W[0-9A-Z]{26})"'), "w")
    s = t.filter(pc.is_in(x, want))
    for v in s["name"].to_pylist():
        d = json.loads(v)
        for l in d["languages"]:
            lang[ids[d["work"]]][l] += 1
    if i % 500 == 0:
        print("languages", i, len(lang), flush=True)
for k, r in W.items():
    r["lang"] = lang[k].most_common(1)[0][0] if k in lang else None
lc = collections.Counter(r["lang"] or "unknown" for r in W.values())
# split by author: works joined by a shared author stay together
par = {}


def find(a):
    while par.setdefault(a, a) != a:
        par[a] = par[par[a]]
        a = par[a]
    return a


for r in W.values():
    for a in r["authors"][1:]:
        par[find(a)] = find(r["authors"][0])


def is_val(r):
    return (
        int(hashlib.sha256(("split1:" + find(r["authors"][0])).encode()).hexdigest()[:8], 16) % 1000
        < 20
    )


keys = list(W)
random.Random(7).shuffle(keys)
sizes = collections.Counter(find(r["authors"][0]) for r in W.values())
big = {g for g, c in sizes.items() if c > 5000}
with open(OUT + "/train.jsonl", "w") as a, open(OUT + "/val.jsonl", "w") as b:
    for k in keys:
        v = is_val(W[k]) and find(W[k]["authors"][0]) not in big
        n["val" if v else "train"] += 1
        (b if v else a).write(json.dumps(W[k], ensure_ascii=False) + "\n")
n["largest_author_group"] = max(sizes.values())
n["author_groups"] = len(sizes)
json.dump(
    {
        "counts": n,
        "description_chars": band,
        "languages_usable": lc.most_common(40),
        "language_known": len(W) - lc["unknown"],
        "wd_genres_top": collections.Counter(
            g for r in W.values() for g in r["wd_genres"]
        ).most_common(60),
    },
    open(OUT + "/counts.json", "w"),
    indent=1,
    ensure_ascii=False,
)
print(open(OUT + "/counts.json").read())
