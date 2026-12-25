import json, re, random
from common import text, plain
LAB = {"science fiction": "science_fiction", "fantasy": "fantasy", "romance": "romance", "horror": "horror", "mystery and detective stories": "mystery", "historical fiction": "historical_fiction", "biography": "biography", "selfhelp": "self-help", "true crime": "true_crime", "humor": "humor", "thrillers": "thrillers", "business": "business", "cooking": "cooking", "military history": "military_history", "poetry": "poetry"}
ex = json.load(open("eval_exclude.json")); A = set(ex["authors"]); W = set(ex["works"]); T = set(ex["titles"])
tr = json.load(open("train.json")); TA = {a for r in tr for a in r["authors"]}; TK = {r["key"] for r in tr}
dev = []
for line in open("works_desc.jsonl"):
    d = json.loads(line)
    if not d.get("title") or d["key"] in W or d["key"] in TK or d["title"].lower() in T: continue
    au = [a for a in d["authors"] if a]
    if not au or set(au) & (A | TA): continue
    desc = plain(d["description"])
    if not (200 <= len(desc) <= 4000): continue
    subs = {re.sub(r"[^a-z0-9 ]", "", s.lower()).strip() for s in d["subjects"] if isinstance(s, str)}
    hit = {LAB[s] for s in subs if s in LAB}
    if len(hit) != 1: continue
    dev.append({"key": d["key"], "title": d["title"], "authors": au, "label": hit.pop(), "text": text(d["title"], desc)})
random.Random(3).shuffle(dev)
from collections import Counter, defaultdict
by = defaultdict(list)
for r in dev: by[r["label"]].append(r)
out = [r for l in by for r in by[l][:150]]
json.dump(out, open("dev.json", "w")); print(len(dev), len(out), Counter(r["label"] for r in out))
