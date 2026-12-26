"""Sampled passages of the Gutenberg books matched to usable catalog works; resumable.

Reads data/gutenberg.jsonl and the export; one work per Gutenberg book, description of 200 characters or more.
Fetches each text once from PGLAF's mirror, one request a second, and keeps 16 passages of about 500
characters spread from 5% to 95% of the book, starting at a sentence. Appends to data/pg_passages.jsonl."""
import csv, gzip, io, json, os
from pgtext import fetch, passages
OUT = "data/pg_passages.jsonl"
G = {d["work"]: d for d in map(json.loads, open("data/gutenberg.jsonl")) if d["split"]}
pg = {int(r["Text#"]): r for r in csv.DictReader(io.TextIOWrapper(gzip.open("data/pg/catalog.csv.gz"), encoding="utf-8"))}
rows = {}
for s in ("train", "val"):
    for l in open(f"data/{s}.jsonl"):
        d = json.loads(l)
        if d["id"] in G and d["chars"] >= 200:
            n = G[d["id"]]["gutenberg"][0]
            if n in pg and (n not in rows or d["chars"] > rows[n]["chars"]): rows[n] = d
done = {json.loads(l)["gutenberg"] for l in open(OUT)} if os.path.exists(OUT) else set(); print("books", len(rows), "done", len(done), flush=True)
n = 0; miss = 0
with open(OUT, "a") as o:
    for g in sorted(rows):
        if g in done: continue
        t = fetch(g); p = passages(t) if t else None
        if t is None: miss += 1
        if miss > 100 and miss > n: raise SystemExit("too many failures")
        o.write(json.dumps({"gutenberg": g, "id": rows[g]["id"], "title": rows[g]["title"], "authors": rows[g]["authors"], "text": rows[g]["text"], "lang": rows[g]["lang"], "shelves": pg[g]["Bookshelves"], "passages": p, "found": t is not None}) + "\n"); o.flush(); n += 1
        if n % 100 == 0: print(n, "missing", miss, flush=True)
print("PG-DONE", n, "missing", miss, flush=True)
