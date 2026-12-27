"""The neighbour test on every 97th work of the last seed (natural mix), at growing corpus sizes: gpu_scale.py. Run in gpu-check/ after gpu_check.py."""
import sys; sys.argv=["x","none"]; src=open("gpu_check.py").read(); exec(src[:src.index('if sys.argv[1]=="sample"')])
L=[json.loads(l)["text"] for i,l in enumerate(open(C+"run-final/texts.jsonl")) if i%97==0]; T={}; P=[]
for t in L:
    b,_,g=t.partition(K); P.append(([T.setdefault(p,len(T)) for p in b.split(H)],T.setdefault(g,len(T)) if g.strip() else None))
T=list(T); d=np.array([described(t) for t in L]); print("works",len(L),"distinct texts",len(T),"described",d.sum(),flush=True); rs=np.random.RandomState(0)
q=np.concatenate([rs.choice(np.where(d)[0],500,0),rs.choice(np.where(~d)[0],500,0)]); rest=rs.permutation(np.setdiff1d(np.arange(len(L)),q)); src=open(C+"embed.py").read(); src=src[:src.index("done, began, pending")]
def pack(v): s=np.abs(v).max(1,keepdims=True)/127; s[s==0]=1; return unit(np.round(v/s).astype(np.int8)*s.astype(np.float32))
for m,f in M.items():
    sys.argv=["embed.py",f,"x","x"]; G={}; exec(src,G); t=time.time(); B=G["embed"](T); g=time.time()-t; t=time.time(); A=rust(m,T,os.cpu_count(),4000); print("##",m,"graphics card %.0f s, 8-bit on the processor %.0f s"%(g,time.time()-t),flush=True)
    A,B=books(A,P),books(B,P); c=(A*B).sum(1); ok=np.linalg.norm(A,axis=1)>0; print("  same text, mean %.4f, 1st percentile %.4f, least %.4f"%(c[ok].mean(),np.percentile(c[ok],1),c[ok].min())); X,Y,Q=pack(A),pack(B),A[q]
    for n in (20000,100000,len(rest)):
        r=rest[:n]; sx,sy=Q@X[r].T,Q@Y[r].T; a,b=np.argpartition(-sx,10,1)[:,:10],np.argpartition(-sy,10,1)[:,:10]; o=np.array([len(set(u)&set(v)) for u,v in zip(a,b)])*10
        l=np.take_along_axis(sx,a,1).mean(1)-np.take_along_axis(sx,b,1).mean(1); print("  corpus %d: ten kept %.1f%% (described %.1f, not %.1f), first unchanged %.1f%%, similarity lost mean %.5f largest %.5f"%(n,o.mean(),o[:500].mean(),o[500:].mean(),100*(sx.argmax(1)==sy.argmax(1)).mean(),l.mean(),l.max()),flush=True)
