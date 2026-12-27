"""The two committed fixtures made again with a model pack, all 384 numbers: small.py <model id>. Text format 4, descriptions from desc-all.json."""
import importlib.util,json,os,subprocess,sys
R=os.path.expanduser("~/Projects/bookclerk-embed-train/"); S=R+"taste/crates/bookclerk-discover/"; m=sys.argv[1]
sp=importlib.util.spec_from_file_location("f",S+"scripts/taste_grouping_fixture.py"); f=importlib.util.module_from_spec(sp); sp.loader.exec_module(f)
D=json.load(open("desc-all.json")); T={}; W=lambda t,q=False: T.setdefault((t,q),len(T))
def plan(title,genre,desc):
    h="\n".join(x for x in (title.strip(),genre) if x); return [W(h+"\n"+c if c else h) for c in f.chunks(f.clean(desc))],(W(genre) if genre else None)
q={l.split("\t")[0]:l.rstrip("\n").split("\t") for l in open(S+"src/testdata/search_queries.tsv")}
out=[]
ref=[l.rstrip("\n").split("\t") for l in open(S+"src/testdata/reference_corpus.tsv") if l.strip() and not l.startswith("#")]; ri=0
for name in ("taste_eval_run7.tsv","testdata/search_eval_run11.tsv"):
    rows=[]
    for l in open(S+"src/"+name):
        x=l.rstrip("\n").split("\t")
        if x[0] in("work","candidate"): p=plan(x[2],x[4],D.get(x[1],""))
        elif x[0]=="reference": g,t,d=ref[ri]; ri+=1; assert g==x[4],(g,x[4]); p=plan(t,g,d)
        elif x[0]=="query": p=([W(x[2],True)],None)
        else: p=None
        rows.append((x,p))
    out.append((name,rows))
assert ri==len(ref),(ri,len(ref))
v=json.loads(subprocess.run([R+"pack-build/target/release/examples/embed",R+"pack-build/out",m],input=json.dumps([{"text":t,"query":k} for t,k in T]).encode(),capture_output=True,check=True).stdout)["vectors"]
os.makedirs(f"small/{m}",exist_ok=True)
for name,rows in out:
    with open(f"small/{m}/{os.path.basename(name)}","w") as o:
        for x,p in rows:
            if p:
                w=f.unit([sum(c) for c in zip(*(f.unit(v[i]) for i in p[0]))])
                if p[1] is not None: w=f.unit(f.add(w,f.unit(v[p[1]])))
                x=x[:5]+[f.hexed(w)]
            o.write("\t".join(x)+"\n")
print(m,"texts",len(T))
