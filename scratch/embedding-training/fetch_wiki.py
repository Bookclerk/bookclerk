"""Runs on Astraeus (needs Wikipedia + Gutenberg access). Stdlib only.
  python3 fetch_astraeus.py wiki   -> wiki_ml.json   (intro extracts per language for works_ml.json)
  python3 fetch_astraeus.py gut    -> gut_books.json (Gutenberg metadata, summary, chapter headings, text sample)
"""
import json, sys, time, re, urllib.request, urllib.parse, collections
UA = {"User-Agent": "BookclerkEmbeddingBench/0.1 (research script; one-off)"}
def get(url, raw=False, timeout=60):
    for i in range(4):
        try:
            with urllib.request.urlopen(urllib.request.Request(url, headers=UA), timeout=timeout) as r:
                b = r.read()
                return b if raw else json.loads(b)
        except Exception as e:
            print("retry", url[:90], e, file=sys.stderr); time.sleep(5 * (i + 1))
    return None
def wiki():
    works = json.load(open("works_ml.json"))
    for lang in ("en", "es", "fr", "de"):
        titles = [w["titles"][lang] for w in works if lang in w["titles"]]
        ext = {}
        for i in range(0, len(titles), 20):
            batch = titles[i:i + 20]
            q = urllib.parse.urlencode({"action": "query", "prop": "extracts", "exintro": 1, "explaintext": 1,
                                        "exlimit": 20, "redirects": 1, "format": "json", "titles": "|".join(batch)})
            d = get(f"https://{lang}.wikipedia.org/w/api.php?{q}") or {}
            norm = {n["to"]: n["from"] for n in d.get("query", {}).get("normalized", [])}
            redir = {n["to"]: n["from"] for n in d.get("query", {}).get("redirects", [])}
            for p in d.get("query", {}).get("pages", {}).values():
                t = p.get("title"); t = redir.get(t, t); t = norm.get(t, t)
                if p.get("extract"): ext[t] = p["extract"]
            time.sleep(1)
        for w in works:
            t = w["titles"].get(lang)
            if t and t in ext: w.setdefault("desc", {})[lang] = ext[t][:2000]
        print(lang, len(ext), file=sys.stderr)
    json.dump(works, open("wiki_ml.json", "w"), ensure_ascii=False)
TOPICS = {"crime": "detective", "science fiction": "science fiction", "romance": "love stories", "adventure": "adventure",
          "humour": "humor", "children": "juvenile", "horror": "horror", "war": "war", "historical": "historical fiction",
          "sea": "sea stories", "fairy tales": "fairy tales", "western": "western"}
HEAD = re.compile(r"^\s*(chapter|chapitre|kapitel|cap[ií]tulo|book|livre|buch|libro|part|partie|teil|parte)\b[\s\.:]*([ivxlcdm]+|\d+|[a-zéèêûô]+)?\b.{0,80}$", re.I)
def chapters(text):
    lines = text.splitlines(); out = []
    for i, l in enumerate(lines):
        if HEAD.match(l) and len(l.strip()) < 90:
            nxt = next((x.strip() for x in lines[i + 1:i + 4] if x.strip()), "")
            title = l.strip() + ((" " + nxt) if nxt and len(nxt) < 90 and not HEAD.match(nxt) else "")
            out.append(title)
    seen = set(); res = []
    for t in out:
        if t.lower() not in seen: seen.add(t.lower()); res.append(t)
    return res[:120]
def strip_pg(t):
    a = re.search(r"\*\*\* ?START OF (THE|THIS) PROJECT GUTENBERG[^\n]*\n", t)
    b = re.search(r"\*\*\* ?END OF (THE|THIS) PROJECT GUTENBERG", t)
    return t[a.end() if a else 0: b.start() if b else len(t)]
def gut():
    books = {}; hits = collections.defaultdict(set)
    for lang in ("en", "fr", "de", "es"):
        for lab, topic in TOPICS.items():
            d = get("https://gutendex.com/books/?" + urllib.parse.urlencode({"languages": lang, "topic": topic}), timeout=120) or {}
            for b in d.get("results", [])[:32]:
                hits[b["id"]].add(lab)
                books[b["id"]] = dict(id=b["id"], title=b["title"], lang=lang, authors=[a["name"] for a in b["authors"]],
                                      summary=(b.get("summaries") or [""])[0], subjects=b["subjects"], shelves=b["bookshelves"],
                                      url=next((v for k, v in b["formats"].items() if k.startswith("text/plain") and not v.endswith(".zip")), None))
            print(lang, lab, len(d.get("results", [])), file=sys.stderr); time.sleep(1)
    out = []
    for bid, b in books.items():
        if len(hits[bid]) != 1 or not b["url"]: continue
        raw = get(b["url"], raw=True, timeout=120)
        if not raw: continue
        text = strip_pg(raw.decode("utf-8", "replace"))
        if len(text) < 20000: continue
        b["label"] = next(iter(hits[bid])); b["chapters"] = chapters(text)
        b["chars"] = len(text); b["text"] = text[:600000]
        out.append(b); time.sleep(0.5)
        if len(out) % 25 == 0: print("texts", len(out), file=sys.stderr)
    json.dump(out, open("gut_books.json", "w"), ensure_ascii=False)
    print("done", len(out), collections.Counter((b["lang"], b["label"]) for b in out), file=sys.stderr)
{"wiki": wiki, "gut": gut}[sys.argv[1]]()
