import json, random, re
from common import text, plain
ex = json.load(open("eval_exclude.json")); A = set(ex["authors"]); W = set(ex["works"]); T = set(ex["titles"])
rows = []
for line in open("works_desc.jsonl"):
    try: d = json.loads(line)
    except Exception: continue
    if not d.get("title") or d["key"] in W or d["title"].lower() in T or (set(a for a in d["authors"] if a) & A): continue
    desc = plain(d["description"])
    if not (200 <= len(desc) <= 4000) or not d["authors"]: continue
    subs = sorted({re.sub(r"[^a-z0-9 ]", "", s.lower()).strip() for s in d["subjects"] if isinstance(s, str)} - {""})
    rows.append({"key": d["key"], "title": d["title"], "authors": [a for a in d["authors"] if a], "subjects": subs, "text": text(d["title"], desc), "short": d["title"]})
print("usable", len(rows), "with subjects", sum(bool(r["subjects"]) for r in rows))
random.Random(7).shuffle(rows)
N = int(__import__("sys").argv[1]); json.dump(rows[:N], open("train.json", "w")); json.dump(rows[N:N+1500], open("val.json", "w"))
print("train", N, "val", len(rows[N:N+1500]))
