"""Fills intros that fetch_wiki.py lost to Wikipedia's rate limit, and adds each work's authors.

Usage: python3 wiki_fill.py   (beside wiki_ml.json; rewrites it)

Reads the server's Retry-After on a 429. Authors are Wikidata P50 item ids, so that the
four-language test can leave out books by the same author, as the 765-book test does.
"""
import json, time, urllib.error, urllib.parse, urllib.request
UA = {"User-Agent": "BookclerkEmbeddingBench/0.1 (research script; one-off)"}
def get(url):
    for i in range(8):
        try:
            with urllib.request.urlopen(urllib.request.Request(url, headers=UA), timeout=60) as r: return json.load(r)
        except urllib.error.HTTPError as e:
            wait = int(e.headers.get("Retry-After") or 0) if e.code == 429 else 0
            print("HTTP", e.code, "wait", wait, flush=True); time.sleep(max(wait, 15 * (i + 1)))
        except OSError as e: print(e, flush=True); time.sleep(15)
    raise SystemExit("gave up on " + url[:80])
W = json.load(open("wiki_ml.json"))
for lang in ("en", "es", "fr", "de"):
    miss = [w for w in W if lang in w["titles"] and lang not in w.get("desc", {})]
    for i in range(0, len(miss), 20):
        rows = miss[i:i + 20]
        q = urllib.parse.urlencode({"action": "query", "prop": "extracts", "exintro": 1, "explaintext": 1, "exlimit": 20, "redirects": 1, "format": "json", "maxlag": 5, "titles": "|".join(w["titles"][lang] for w in rows)})
        d = get(f"https://{lang}.wikipedia.org/w/api.php?{q}").get("query", {})
        to = {n["from"]: n["to"] for n in d.get("normalized", []) + d.get("redirects", [])}
        ext = {p["title"]: p["extract"] for p in d.get("pages", {}).values() if p.get("extract")}
        for w in rows:
            t = w["titles"][lang]
            for _ in range(3): t = to.get(t, t)
            if t in ext: w.setdefault("desc", {})[lang] = ext[t][:2000]
        time.sleep(3)
    print(lang, "missing before", len(miss), "after", sum(lang in w["titles"] and lang not in w.get("desc", {}) for w in W), flush=True)
todo = [w for w in W if "authors" not in w]
for i in range(0, len(todo), 50):
    rows = todo[i:i + 50]
    q = urllib.parse.urlencode({"action": "wbgetentities", "ids": "|".join(w["qid"] for w in rows), "props": "claims", "format": "json"})
    e = get(f"https://www.wikidata.org/w/api.php?{q}")["entities"]
    for w in rows:
        w["authors"] = [c["mainsnak"]["datavalue"]["value"]["id"] for c in e.get(w["qid"], {}).get("claims", {}).get("P50", []) if c["mainsnak"].get("datavalue")]
    time.sleep(3)
print("with authors", sum(bool(w["authors"]) for w in W), "of", len(W))
json.dump(W, open("wiki_ml.json", "w"), ensure_ascii=False)
