import json, urllib.request, concurrent.futures as cf, time
o = json.load(open("/mnt/project-files/research/embeddings-2026-11-19/ol_books.json"))
def get(k):
    for _ in range(3):
        try:
            with urllib.request.urlopen(urllib.request.Request(f"https://openlibrary.org{k}.json", headers={"User-Agent": "embedding-research/0.1"}), timeout=30) as r:
                d = json.load(r); return [a["author"]["key"] for a in d.get("authors", []) if isinstance(a.get("author"), dict)]
        except Exception: time.sleep(2)
    return None
with cf.ThreadPoolExecutor(4) as ex: res = list(ex.map(get, [x["key"] for x in o]))
keys = sorted({k for r in res if r for k in r}); miss = sum(r is None for r in res)
json.dump({"authors": keys, "works": [x["key"] for x in o], "titles": [x["title"].lower() for x in o]}, open("eval_exclude.json", "w")); print(len(keys), "authors", miss, "missed")
