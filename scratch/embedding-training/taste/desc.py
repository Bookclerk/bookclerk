"""Descriptions for the committed fixtures' books, by title and first author, from store listings on this machine. Counts only."""
import sqlite3,os,re,json
R=os.path.expanduser("~/Projects/"); S=R+"bookclerk-embed-train/taste/crates/bookclerk-discover/src/"
n=lambda t: re.sub(r"[^a-z0-9]+"," ",re.sub(r"\(.*?\)","",(t or "").lower()).split(":")[0]).strip()
a=lambda t: re.sub(r"[^a-z]","",(t or "").lower())
def first(x):
    try: v=json.loads(x); v=v[0] if v else ""; v=v.get("name","") if isinstance(v,dict) else v
    except Exception: v=(x or "").split(",")[0]
    return a(v)
D={}
for p in ("bookclerk-radar-2026-12-16","bookclerk-radar-unclamped-2026-12-15"):
    c=sqlite3.connect(f"file:{R}{p}/BookclerkFiles/library.db?mode=ro",uri=True)
    for t,au,d in c.execute("select title,authors,description from store_listings where description is not null and length(description)>100"): D.setdefault((n(t),first(au)),d)
print("listings",len(D),list(D)[:2]); out={}
for f in ("taste_eval_run7.tsv","testdata/search_eval_run11.tsv"):
    r=[l.rstrip("\n").split("\t") for l in open(S+f) if l.split("\t")[0] in("work","candidate")]; h=0
    for x in r:
        d=D.get((n(x[2]),first(x[3])))
        if d: out[x[1]]=d; h+=1
    print(f,"with a description",h,"of",len(r))
json.dump(out,open(R+"bookclerk-embed-train/taste-run/desc.json","w"))
