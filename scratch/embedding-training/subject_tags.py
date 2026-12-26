"""Cleaned Open Library subjects of the first 1,000,000 training books: writes data/tags.json, a list of tags a row.

Dropped: tags on more than 2% or fewer than about 1 in 15,000 of the books; formats, awards and administrative tags;
places, peoples and dates; person names; and any tag that is a title or names an author of a test set."""
import collections, itertools, json, re
N = 1_000_000; X = json.load(open("data/pg/leave-out-names.json")); titles = set(X["titles"]); names = {k[0] for k in X["authors"] if len(k[0]) > 4}
ADMIN = re.compile(r"new york times|bestsell|review|open.?syllabus|large type|accessible|protected daisy|in library|internet archive|overdrive|lending|staff pick|award|prize|medal|collection|pictorial|comic|graphic novel|specimen|catalog|congress|exhibition|early works|dictionar|handbook|manual|textbook|study guide|study and teaching|examination|problems, exercises|criticism|interpretation|periodical|bibliograph|statistics|encyclop|translation|literary collections|general$|^general|nonfiction|juvenile|children's (fiction|stories)|board book|reader|language material|sources|case studies|interviews|correspondence|research|methodology|standards|law and legislation|government policy|aspects$|history$|conditions$|relations$|century|genre\)|series:|=|:|https?")
PLACE = re.compile(r"united states|america|britain|england|english|france|french|german|ital|spain|spanish|russia|soviet|china|chinese|japan|india|africa|canad|austral|europe|asia|ireland|irish|scot|wales|israel|jew|greek|greece|roman\b|rome|mexic|brazil|latin|london|paris|new york|california|texas|\([a-z .]+\)$|\bstate\b|city$|county|\bn\. ?t\.|\bo\. ?t\.")
D, c = [], collections.Counter()
for l in itertools.islice(open("data/train.jsonl"), N):
    s = []
    for t in json.loads(l)["subjects"]:
        t = " ".join(str(t).lower().replace("--", ",").split()); t = re.sub(r",? *\bfiction\b,? *|, general$| / general$", ", ", t).strip(" ,/") if "science fiction" not in t else t
        if 3 < len(t) < 45 and t.isascii() and not re.search(r"\d", t) and not ADMIN.search(t) and not PLACE.search(t) and t not in titles and not set(re.findall(r"\w+", t)) & (names if "," in t else set()): s.append(re.sub(r"\s*/\s*|,\s*", " ", t).strip())
    s = sorted(set(s)); D.append(s); c.update(s)
ok = {t for t, n in c.items() if N / 15000 <= n <= 0.02 * N}; D = [[t for t in s if t in ok] for s in D]; json.dump(D, open("data/tags.json", "w"))
print("tags", len(ok), "rows with one or more", sum(map(bool, D)), "of the first 100,000", sum(map(bool, D[:100000])), "a row", round(sum(map(len, D)) / max(1, sum(map(bool, D))), 1)); import random; print(random.Random(4).sample(sorted(ok), 60)); print([t for t, _ in c.most_common(40) if t in ok])
