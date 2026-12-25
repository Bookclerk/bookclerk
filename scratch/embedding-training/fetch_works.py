# Streams the Open Library works dump and keeps works that have a description.
import gzip, json, sys, urllib.request
URL = "https://openlibrary.org/data/ol_dump_works_latest.txt.gz"
req = urllib.request.Request(URL, headers={"User-Agent": "embedding-research/0.1"})
n = kept = 0
with urllib.request.urlopen(req, timeout=120) as r, gzip.GzipFile(fileobj=r) as g, open("works_desc.jsonl", "w") as out:
    for line in g:
        n += 1
        try:
            d = json.loads(line.split(b"\t", 4)[4])
        except Exception:
            continue
        x = d.get("description")
        if isinstance(x, dict):
            x = x.get("value")
        if not isinstance(x, str) or len(x) < 150:
            continue
        kept += 1
        out.write(json.dumps({
            "key": d.get("key"), "title": d.get("title"),
            "authors": [a.get("author", {}).get("key") if isinstance(a.get("author"), dict) else a.get("author") for a in d.get("authors", []) if isinstance(a, dict)],
            "subjects": d.get("subjects", [])[:30], "description": x[:6000],
        }) + "\n")
        if n % 2000000 == 0:
            print(n, kept, file=sys.stderr, flush=True)
print("done", n, kept, file=sys.stderr)
