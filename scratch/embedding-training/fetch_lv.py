"""LibriVox's own book summaries (public domain), joined to Project Gutenberg texts: fetch_lv.py <Open Library records>

Writes data/librivox.jsonl: {"gutenberg","title","authors","text","lang"}. Left out: books by an author, or with a title,
of the test, dev and Wikipedia-test sets or of data/drop-authors.json (by name), and summaries that name Wikipedia."""
import collections, json, os, re, sys, time, unicodedata, urllib.request
from catalog import *
from common import plain
UA = {"User-Agent": "embedding-research/0.1"}; RAW = "data/pg/librivox_raw.jsonl"
if not os.path.exists(RAW):
    out, off = [], 0
    while True:
        u = f"https://librivox.org/api/feed/audiobooks/?format=json&limit=500&offset={off}&fields={{id,title,description,url_text_source,language,authors}}"
        for t in range(5):
            try: d = json.load(urllib.request.urlopen(urllib.request.Request(u, headers=UA), timeout=180)).get("books") or []; break
            except urllib.error.HTTPError as e:
                if e.code == 404: d = []; break
                time.sleep(30)
            except (OSError, ValueError): time.sleep(30)
        else: sys.exit("LibriVox does not answer")
        out += d; print(off, len(out), flush=True); off += 500; time.sleep(2)
        if not d: break
    with open(RAW + ".tmp", "w") as o: o.write("".join(json.dumps(x, ensure_ascii=False) + "\n" for x in out))
    os.replace(RAW + ".tmp", RAW)
n = lambda s: " ".join(re.findall(r"\w+", unicodedata.normalize("NFKD", s).encode("ascii", "ignore").decode().lower()))
def key(last, first): return (n(last), n(first)[:1])
ex = json.load(open("eval_exclude.json")); dev = json.load(open("dev.json")); wiki = json.load(open("wiki_ml.json"))
bad = {fmt("P", olid(a)) for a in ex["authors"]} | {fmt("P", olid(a)) for d in dev for a in d["authors"]} | set(json.load(open("data/drop-authors.json"))); keys = set(); wq = {q for w in wiki for q in w.get("authors", [])}
for f in files(sys.argv[1]):
    for r in rows(f, [3]).to_pylist():
        if fmt("P", r["key"]) in bad:
            s = json.loads(r["name"])["name"]; p = s.split(",") if "," in s else [s.split()[-1] if s.split() else "", " ".join(s.split()[:-1])]; keys.add(key(p[0], p[1]))
titles = {n(t) for t in ex["titles"]} | {n(d["title"]) for d in dev if d.get("title")} | {n(t) for w in wiki for t in w["titles"].values()}
json.dump({"authors": sorted(keys), "titles": sorted(titles)}, open("data/pg/leave-out-names.json", "w")); c = collections.Counter(); best = {}
for x in map(json.loads, open(RAW)):
    m = re.search(r"gutenberg\.org/(?:ebooks|etext|files|cache/epub)/(\d+)", x.get("url_text_source") or ""); t = plain(x.get("description") or ""); c["recordings"] += 1
    if not m: c["no Gutenberg text"] += 1; continue
    if "wikipedia" in t.lower(): c["names Wikipedia"] += 1; continue
    t = re.split(r"Books in this series|Other books|Proof-?listen", t)[0]; t = re.sub(r"[\(\[-]*\s*(summary|introduction|description|from the|adapted|written)?\s*\b(by|from)\b[^.()]{0,60}[\)\]]\s*$", "", t, flags=re.I).strip()
    if len(t) < 200: c["short"] += 1; continue
    if any(key(a.get("last_name") or "", a.get("first_name") or "") in keys for a in x["authors"]) or n(x["title"]) in titles: c["test, dev or library author"] += 1; continue
    g = int(m[1]); c["kept"] += 1
    if g not in best or len(t) > len(best[g]["d"]): best[g] = {"gutenberg": g, "title": x["title"], "authors": [f"lv{a['id']}" for a in x["authors"]], "d": t[:1600], "lang": x["language"]}
with open("data/librivox.jsonl", "w") as o:
    for b in best.values(): d = b.pop("d"); o.write(json.dumps({**b, "text": b["title"] + "\n" + d}, ensure_ascii=False) + "\n")
print("LV-DONE", dict(c), "distinct books", len(best), flush=True)
