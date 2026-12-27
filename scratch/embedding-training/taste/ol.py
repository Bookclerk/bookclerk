"""Open Library descriptions for the fixtures' books not found in the store listings, from the local dump: title, then author's name."""
import glob,gzip,json,os,re,subprocess
R=os.path.expanduser("~/Projects/"); S=R+"bookclerk-embed-train/taste/crates/bookclerk-discover/src/"; D=R+"bookclerk-catalog-build/dumps/"
n=lambda t: re.sub(r"[^a-z0-9]+"," ",re.sub(r"\(.*?\)","",(t or "").lower()).split(":")[0]).strip(); a=lambda t: re.sub(r"[^a-z]","",(t or "").lower())
rows=[l.rstrip("\n").split("\t") for f in ("taste_eval_run7.tsv","testdata/search_eval_run11.tsv") for l in open(S+f) if l.split("\t")[0] in("work","candidate")]
want={}
for x in rows: want.setdefault(n(x[2]),set()).add(a(x[3].split(",")[0]))
def lines(p,key):
    q=subprocess.Popen(f"zcat '{p}' | LC_ALL=C grep -F '{key}'",shell=True,stdout=subprocess.PIPE)
    yield from q.stdout
hits=[]
for l in lines(glob.glob(D+"*works*.gz")[0],'"description"'):
    d=json.loads(l.split(b"\t")[-1]); t=n(d.get("title"))
    if t in want:
        s=d["description"]; s=s.get("value") if isinstance(s,dict) else s
        if s and len(s)>100: hits.append((t,[(x.get("author") or {}).get("key") if isinstance(x.get("author"),dict) else x.get("author") for x in d.get("authors",[]) if isinstance(x,dict)],s))
keys={k for _,ks,_ in hits for k in ks if isinstance(k,str)}; print("title hits",len(hits),"authors",len(keys),flush=True); name={}
for l in lines(glob.glob(D+"*authors*.gz")[0],"/authors/"):
    k=l.split(b"\t")[1].decode()
    if k in keys: name[k]=a(json.loads(l.split(b"\t")[-1]).get("name"))
best={}
for t,ks,s in hits:
    for k in ks:
        if name.get(k) in want[t]:
            q=(t,name[k])
            if len(s)>len(best.get(q,"")): best[q]=s
out=json.load(open("desc.json")); m=0
for x in rows:
    q=(n(x[2]),a(x[3].split(",")[0]))
    if x[1] not in out and q in best: out[x[1]]=best[q]; m+=1
json.dump(out,open("desc-all.json","w")); print("added",m,"with a description",sum(x[1] in out for x in rows),"of",len(rows)); print("OL-DONE")
