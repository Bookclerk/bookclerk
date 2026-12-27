"""The checkpoint against stock on translated titles it never trained on: links_test.py. Run in gpu-check/; processor only, 8-bit packs.
Wikidata's new pairs (in pairs-p629, not in pairs) and the held-out pairs. A hit: the other language's title is nearest of all titles there. Counts and scores only."""
import collections,json,subprocess
import numpy as np
R=lambda f:[json.loads(l) for l in open(f"../data/{f}.jsonl")]; k=lambda x:(x["kind"],x["a"],x["b"]); A={k(x) for x in R("pairs")}; works={x["work"] for x in R("pairs")}
S={"new Wikidata pairs, work not trained on":[x for x in R("pairs-p629") if k(x) not in A and x["work"] not in works],"held-out catalog pairs":R("pairs-dev")}
def emb(m,T): 
    o=[]
    for i in range(0,len(T),1000): o+=json.loads(subprocess.run(["nice","-n","19","./embed","packs",m],input=json.dumps([{"text":t} for t in T[i:i+1000]]),capture_output=True,text=True,check=True).stdout)["vectors"]
    v=np.array(o,np.float32); return v/np.maximum(np.linalg.norm(v,axis=1,keepdims=True),1e-9)
rs=np.random.RandomState(0)
for n,X in S.items():
    for kind in ("title","desc"):
        Y=[x for x in X if x["kind"]==kind]
        if len(Y)<30: continue
        lp=np.array(["-".join(sorted((str(x["la"]),str(x["lb"])))) for x in Y]); H={}
        for m in ("bekko-a8m","bookclerk-a8m-1"):
            U,V=emb(m,[x["a"] for x in Y]),emb(m,[x["b"] for x in Y]); s=U@V.T; d=s.diagonal(); H[m]=((s.max(1)<=d+1e-6)*1.+(s.max(0)<=d+1e-6))/2*100
        D=H["bookclerk-a8m-1"]-H["bekko-a8m"]; print("##",n,kind,len(Y))
        for l,M in [("all",np.ones(len(Y),bool)),("any with Japanese",np.array(["jpn" in q for q in lp]))]+[(q,lp==q) for q,c in collections.Counter(lp).most_common(6) if c>=25]:
            if M.sum()<10: continue
            b=[D[M][rs.randint(0,M.sum(),M.sum())].mean() for _ in range(2000)]; print("  %-18s n %4d stock %.1f checkpoint %.1f difference %+.1f (%.1f to %.1f)"%(l,M.sum(),H["bekko-a8m"][M].mean(),H["bookclerk-a8m-1"][M].mean(),D[M].mean(),*np.percentile(b,[2.5,97.5])))
