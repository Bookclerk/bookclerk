import json,sys
R={}
for f in sys.argv[2:]:
    for l in open(f):
        try: r=json.loads(l)
        except ValueError: continue
        if r["tag"].startswith(tuple(sys.argv[1].split(","))) and r.get("epoch") in (10,None): R[r["tag"]]=r
for t,r in R.items(): print(t,r.get("seconds"),{k:round(100*v,1) for k,v in r.items() if k.startswith(("dev_","test_","title_","wiki_","x","series","own_","second_")) and isinstance(v,float)})
