"""Catalog ids of people with the given names, so that their books stay out of training: drop_authors.py <Open Library records> < names.json

Matches the normalized full name; people who share a name are left out too. Writes data/drop-authors.json (ids only)."""

import glob, json, re, sys, unicodedata
from catalog import *

n = lambda s: " ".join(
    re.findall(r"\w+", unicodedata.normalize("NFKD", s).encode("ascii", "ignore").decode().lower())
)


def forms(s):
    a = n(s)
    p = s.split(",")
    return {a, a.replace(" ", "")} | (
        {n(p[1] + " " + p[0]), n(p[1] + p[0]).replace(" ", "")} if len(p) == 2 else set()
    )


want = {x for s in json.load(sys.stdin) for x in forms(s) if len(x) > 4}
ids = []
for f in files(sys.argv[1]):
    for r in rows(f, [3]).to_pylist():
        if forms(json.loads(r["name"])["name"]) & want:
            ids.append(fmt("P", r["key"]))
S = set(ids)
json.dump(sorted(S), open("data/drop-authors.json", "w"))
k = [0, 0]
for i, l in enumerate(open("data/train.jsonl")):
    hit = bool(S & set(json.loads(l)["authors"]))
    k[0] += hit and i < 300000
    k[1] += hit and i < 1000000
print("names", len(want), "people", len(S), "rows dropped of the first 300,000 and 1,000,000:", k)
