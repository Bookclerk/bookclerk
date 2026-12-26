"""Passages of more Gutenberg books, for "a description finds its own book's text": fetch_own.py [books without a summary]

First the books LibriVox has a summary of (data/librivox.jsonl), then a random sample of English and other books with
none. Left out: names and titles in data/pg/leave-out-names.json. Appends to data/own_passages.jsonl; resumable."""
import csv, gzip, io, json, os, random, re, sys, unicodedata
from pgtext import fetch, passages
OUT = "data/own_passages.jsonl"; n = lambda s: " ".join(re.findall(r"\w+", unicodedata.normalize("NFKD", s).encode("ascii", "ignore").decode().lower()))
X = json.load(open("data/pg/leave-out-names.json")); keys, titles = {tuple(k) for k in X["authors"]}, set(X["titles"])
B = {b["gutenberg"]: b for b in map(json.loads, open("data/librivox.jsonl"))}; have = {json.loads(l)["gutenberg"] for l in open("data/pg_passages.jsonl")}; R = {}
for r in csv.DictReader(io.TextIOWrapper(gzip.open("data/pg/catalog.csv.gz"), encoding="utf-8")):
    if r["Type"] != "Text": continue
    g = int(r["Text#"]); au = [a.strip() for a in r["Authors"].split(";") if a.strip()]; ks = [(n(a.split(",")[0]), n(a.split(",")[1])[:1]) for a in au if "," in a]
    if set(ks) & keys or n(re.split(r"[:;\n]", r["Title"])[0]) in titles or n(r["Title"]) in titles: B.pop(g, None); continue
    if au and g not in B and g not in have: R[g] = {"gutenberg": g, "title": " ".join(r["Title"].split()), "authors": au, "text": None, "lang": r["Language"]}
extra = random.Random(5).sample(sorted(R), int(sys.argv[1]) if len(sys.argv) > 1 else 0); todo = [B[g] for g in sorted(B) if g not in have] + [R[g] for g in extra]
done = {json.loads(l)["gutenberg"] for l in open(OUT)} if os.path.exists(OUT) else set(); print("books", len(todo), "done", len(done), flush=True); k = 0
with open(OUT, "a") as o:
    for b in todo:
        if b["gutenberg"] in done: continue
        t = fetch(b["gutenberg"]); p = passages(t) if t else None; o.write(json.dumps({**b, "passages": p}, ensure_ascii=False) + "\n"); o.flush(); k += 1
        if k % 200 == 0: print(k, flush=True)
print("OWN-DONE", flush=True)
