"""The larger own-book test: a quarter of the Gutenberg authors, by name in Gutenberg's catalog, for all their books.

Names, since the two sources of descriptions number authors differently. Writes data/held.json (Gutenberg numbers)."""
import csv, gzip, hashlib, io, json, re, unicodedata
n = lambda s: " ".join(re.findall(r"\w+", unicodedata.normalize("NFKD", s).encode("ascii", "ignore").decode().lower())); H = []
for r in csv.DictReader(io.TextIOWrapper(gzip.open("data/pg/catalog.csv.gz"), encoding="utf-8")):
    k = [n(a.split(",")[0]) + " " + n(a.split(",")[1])[:1] if "," in a else n(a) for a in r["Authors"].split(";") if a.strip()]
    if any(int(hashlib.sha256(x.encode()).hexdigest()[:8], 16) % 4 == 0 for x in k): H.append(int(r["Text#"]))
json.dump(sorted(H), open("data/held.json", "w")); h = set(H); c = [0, 0, 0]
for f in ("pg_passages", "own_passages"):
    for l in open(f"data/{f}.jsonl"):
        d = json.loads(l)
        if d["passages"]: c[0] += d["gutenberg"] in h; c[1] += d["gutenberg"] in h and bool(d["text"]); c[2] += d["gutenberg"] not in h
print("held with text", c[0], "and a description", c[1], "for training", c[2])
