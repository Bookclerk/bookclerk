"""Links catalog works to Project Gutenberg books: gutenberg_match.py <Open Library records> <Wikidata records>

The catalog keeps no Gutenberg ids, so two links are used: Wikidata's P2034 on the work's own Wikidata item,
and an exact normalized title with an author of the same surname and first initial. Writes data/gutenberg.jsonl."""
import collections, csv, glob, gzip, io, json, os, re, sys, unicodedata, urllib.parse, urllib.request
import pyarrow as pa, pyarrow.compute as pc, pyarrow.parquet as pq
from catalog import fmt, rows
UA = {"User-Agent": "embedding-research/0.1"}
def get(u, p):
    if not os.path.exists(p): open(p, "wb").write(urllib.request.urlopen(urllib.request.Request(u, headers=UA), timeout=300).read())
    return p
def norm(s):
    s = unicodedata.normalize("NFKD", s).encode("ascii", "ignore").decode().lower() if s.isascii() or unicodedata.normalize("NFKD", s).encode("ascii", "ignore") else s.lower()
    return " ".join(re.sub(r"[^\w]+", " ", s).split())
def title(s): s = norm(re.split(r"[:;\n]", s)[0]); return re.sub(r"^(the|a|an|le|la|les|der|die|das|el|los|las) ", "", s)
def person(last, first): l, f = norm(last), norm(first); return (l, f[:1]) if l and f else None
os.makedirs("data/pg", exist_ok=True); PG = collections.defaultdict(list); n = 0
for r in csv.DictReader(io.TextIOWrapper(gzip.open(get("https://www.gutenberg.org/cache/epub/feeds/pg_catalog.csv.gz", "data/pg/catalog.csv.gz")), encoding="utf-8")):
    if r["Type"] != "Text": continue
    n += 1
    for a in r["Authors"].split(";"):
        p = a.split(","); k = person(p[0], p[1]) if len(p) > 1 and "[" not in a else None
        if k and title(r["Title"]): PG[(title(r["Title"]), k)].append((int(r["Text#"]), r["Language"]))
print("Gutenberg texts", n, "title and author keys", len(PG), flush=True)
q = "SELECT ?i ?g WHERE { ?i wdt:P2034 ?g }"
wd = json.load(open(get("https://query.wikidata.org/sparql?format=json&query=" + urllib.parse.quote(q), "data/pg/wd.json")))["results"]["bindings"]
Q = collections.defaultdict(set); [Q[b["i"]["value"].split("/")[-1]].add(int(b["g"]["value"])) for b in wd if b["g"]["value"].isdigit()]; print("Wikidata items with a Gutenberg id", len(Q), flush=True)
W = {}
for f in sorted(glob.glob(sys.argv[2] + "/*.parquet")):
    for r in rows(f, [8, 15]).to_pylist():
        d = json.loads(r["name"])
        if d["qid"] in Q: W[fmt("W", r["key"])] = ("wikidata", sorted(Q[d["qid"]]))
print("works by Wikidata", len(W), flush=True)
want = {k for _, k in PG}; people = {}; F = sorted(glob.glob(sys.argv[1] + "/*.parquet"))
for f in F:
    for r in rows(f, [3]).to_pylist():
        w = json.loads(r["name"])["name"].split(","); w = (w[0], w[1]) if len(w) > 1 else (w[0].split()[-1:] + [""])[0:1] + [" ".join(w[0].split()[:-1])]
        k = person(*w) if len(w) == 2 and w[0] else None
        if k in want: people[fmt("P", r["key"])] = k
print("people with a matching name", len(people), flush=True); titles = {t for t, _ in PG}
for f in F:
    for r in rows(f, [2]).to_pylist():
        d = json.loads(r["name"]); t = title(d["title"])
        if t not in titles: continue
        for a in d["authors"]:
            g = PG.get((t, people.get(a)))
            if g: W.setdefault(fmt("W", r["key"]), ("title", sorted({x for x, _ in g}))); break
train = {}; 
for s in ("train", "val"):
    for l in open(f"data/{s}.jsonl"): d = json.loads(l); train[d["id"]] = s
c = collections.Counter()
with open("data/gutenberg.jsonl", "w") as o:
    for w, (how, g) in W.items():
        s = train.get(w); c[how] += 1; c[f"{how}, {s or 'no usable description'}"] += 1; o.write(json.dumps({"work": w, "how": how, "gutenberg": g, "split": s}) + "\n")
print(dict(c), "distinct Gutenberg books", len({x for _, g in W.values() for x in g}), "of training rows", len({x for w, (_, g) in W.items() if train.get(w) == "train" for x in g}), flush=True)
