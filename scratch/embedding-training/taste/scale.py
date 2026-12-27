"""How the numbers Discover and search set limits on move from Bekko to the new model: scale.py. Open Library books and the judged queries; counts only."""
import numpy as np,os
rng=np.random.RandomState(0)
def rd(p,kinds=("work","candidate")):
    r=[l.rstrip("\n").split("\t") for l in open(p,newline="\n")]; f=lambda K:[x for x in r if x[0] in K]
    v=lambda R:(lambda a:a/np.linalg.norm(a,axis=1,keepdims=True))(np.array([np.frombuffer(bytes.fromhex(x[5]),np.int8) for x in R],float)); return r,f,v
for m in ("bekko-a8m","bookclerk-a8m-1"):
    print("##",m)
    for name,p,kp in (("7 kinds",f"out/{m}/t2.tsv",None),("20 close kinds",f"sub-out/{m}/sub.tsv",f"sub-out/{m}/sub-kinds.tsv")):
        r,f,v=rd(p); W=f(("work",)); V=v(W); K=dict(l.rstrip("\n").split("\t") for l in open(kp,newline="\n")) if kp else None
        k=np.array([K[x[1]] if K else x[4].split(";")[0] for x in W]); a=rng.randint(0,len(W),400000); b=rng.randint(0,len(W),400000); c=(V[a]*V[b]).sum(1); s=(k[a]==k[b])&(a!=b); o=k[a]!=k[b]
        q=lambda x:"/".join("%.2f"%y for y in np.percentile(x,[10,50,90])); print(f"  cosine, {name}: same kind {q(c[s])}, other kind {q(c[o])}, gap of medians {np.median(c[s])-np.median(c[o]):.2f}")
        C=[];
        for g in sorted(set(k)):
            i=np.where(k==g)[0]
            for _ in range(20): j=rng.choice(i,5,0); u=V[j].sum(0); C.append((V[j]@(u/np.linalg.norm(u))).mean())
        print(f"    five books of a kind to their own middle: {np.median(C):.2f}")
    r,f,v=rd(f"small/{m}/search_eval_run11.tsv"); B=f(("work","candidate")); Q=f(("query",)); S=v(Q)@v(B).T; Z=(S-S.mean(1,keepdims=True))/S.std(1,keepdims=True)
    print("  search, 40 queries over",len(B),"books: books a query at standing 1+/2+/4+: "+" / ".join("%.0f"%np.median((Z>=t).sum(1)) for t in (1,2,4)),"| best standing, median %.1f, largest %.1f"%(np.median(Z.max(1)),Z.max()))
    kn=[(i,j) for i,x in enumerate(Q) if x[3]=="known item" for j,y in enumerate(B) if y[2].lower()==x[4].lower()]; print("    described book's standing:",sorted(round(float(Z[i,j]),1) for i,j in kn))
