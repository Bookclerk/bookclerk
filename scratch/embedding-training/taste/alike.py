"""Authors against each other, as "similar authors" measures them (similar_entities.rs): alike.py. Open Library books; counts only."""
import numpy as np,collections
U=lambda a:a/np.linalg.norm(a,axis=-1,keepdims=True)
for name,p,kp in (("7 kinds","out/%s/t2.tsv",0),("20 close kinds","sub-out/%s/sub.tsv","sub-out/%s/sub-kinds.tsv")):
    for m in ("bekko-a8m","bookclerk-a8m-1"):
        R=[l.rstrip("\n").split("\t") for l in open(p%m,newline="\n")]; V=U(np.array([np.frombuffer(bytes.fromhex(x[5]),np.int8) for x in R],float)); K=dict(l.rstrip("\n").split("\t") for l in open(kp%m,newline="\n")) if kp else None
        A=collections.defaultdict(list); [A[x[3].split(",")[0].strip()].append(i) for i,x in enumerate(R) if x[3].strip()]; A={a:i for a,i in A.items() if len(i)>=2}
        k=[collections.Counter(K[R[i][1]] if K else R[i][4].split(";")[0] for i in v).most_common(1)[0][0] for v in A.values()]; k=np.array(k); mu=V.mean(0)
        raw=U(np.array([V[i].mean(0) for i in A.values()])); cen=U(np.array([(V[i]-mu).mean(0) for i in A.values()])); t=np.triu_indices(len(k),1); s=(k[:,None]==k)[t]
        for lab,X,lim in (("library mean taken out",cen,.2),("raw, few books",raw,.65)):
            c=(X@X.T)[t]; print(f"{name:14s} {m:16s} {lab:24s} authors {len(k)} | same kind median {np.median(c[s]):.2f}, other kind {np.median(c[~s]):.2f} | listed at {lim}: same kind {100*(c[s]>=lim).mean():.0f}%, other kind {100*(c[~s]>=lim).mean():.1f}%, all pairs {100*(c>=lim).mean():.1f}%")
