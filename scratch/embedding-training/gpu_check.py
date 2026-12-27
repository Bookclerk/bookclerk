"""Can the float model on the graphics card make the catalog's vectors, when a library asks with the 8-bit pack? gpu_check.py sample|gpu|cpu|speed|score
Texts: 20,000 of the last seed's, half without a description, half with one, by the catalog's own rule (pieces, kinds). Run in gpu-check/."""
import json,os,re,subprocess,sys,time,random
from concurrent.futures import ThreadPoolExecutor
import numpy as np
C=os.path.expanduser("~/Projects/bookclerk-catalog-embed/"); K,H="\x1e","\x1f"; M={"bekko-a8m":C+"bekko","bookclerk-a8m-1":"float-new"}
unit=lambda v:np.divide(v,np.linalg.norm(v,axis=-1,keepdims=True),out=np.zeros_like(v),where=np.linalg.norm(v,axis=-1,keepdims=True)>1e-7)
def parts():
    L=[json.loads(l) for l in open("sample.jsonl")]; T={}; P=[]
    for x in L:
        b,_,g=x["text"].partition(K); P.append(([T.setdefault(p,len(T)) for p in b.split(H)],T.setdefault(g,len(T)) if g.strip() else None))
    return L,list(T),P
def books(V,P): return unit(np.stack([(lambda t:t+V[k] if k is not None else t)(V[p[0]] if len(p)==1 else unit(V[p].sum(0))) for p,k in P])).astype(np.float32)
def lang(t):
    if re.search(r"[^\x00-\u024f\u2000-\u206f]",t): return "other script"
    w=set(re.findall(r"\w+",t.lower())); S={"en":"the and of with his her this from","de":"und der die das nicht ein mit ist","fr":"les des une dans est pour qui sur","es":"los las una por con para del como","it":"della che gli nel sono una per","nl":"het een van zijn met voor niet"}
    s={k:len(w&set(v.split())) for k,v in S.items()}; k=max(s,key=s.get); return k if s[k]>=2 else "unclear"
def rust(m,T,procs,chunk=400):
    J=[T[i:i+chunk] for i in range(0,len(T),chunk)]
    def one(x): o=json.loads(subprocess.run(["nice","-n","19","./embed","packs",m],input=json.dumps([{"text":t} for t in x]),capture_output=True,text=True,check=True).stdout); assert not o["fallbacks"]; return np.array(o["vectors"],np.float32)
    with ThreadPoolExecutor(procs) as p: return np.concatenate(list(p.map(one,J)))
def described(t):
    b=t.split(K)[0].split(H)[0]; l=b.split("\n"); return len(l)>=2 and len(l[-1])>=150
if sys.argv[1]=="sample":
    random.seed(5); A,B=[],[]; f=open(C+"run-final/texts.jsonl"); n=d=0
    for i,l in enumerate(f):
        if i%97: continue
        n+=1; x=json.loads(l); (B if described(x["text"]) else A).append(x)
    print("scanned",n,"with a description of 150 characters or more",len(B)/n); by={}
    for x in B: by.setdefault(lang(x["text"]),[]).append(x)
    print("found",{k:len(v) for k,v in by.items()}); per=10000//len(by); S=[]
    for v in by.values(): random.shuffle(v); S+=v[:per]
    s={x["id"] for x in S}; r=[x for x in B if x["id"] not in s]; random.shuffle(r); S+=r[:10000-len(S)]; S+=random.sample(A,10000); random.shuffle(S)
    with open("sample.jsonl","w") as o: [o.write(json.dumps(x,ensure_ascii=False)+"\n") for x in S]
    print(len(S),"described",sum(described(x["text"]) for x in S))
elif sys.argv[1]=="gpu":
    src=open(C+"embed.py").read(); src=src[:src.index("done, began, pending")]; L,T,P=parts()
    for m,f in M.items():
        sys.argv=["embed.py",f,"x","x"]; G={}; exec(src,G); G["embed"](T[:2000]); t=time.time(); V=G["embed"](T); e=time.time()-t; np.save(f"gpu-{m}.npy",V)
        D=[t for t in T if len(t)>=200]; Q=[t for t in T if len(t)<200]; r=[]
        for X in (Q,D): X=(X*20)[:60000]; t=time.time(); G["embed"](X); r.append(len(X)/(time.time()-t))
        print(m,"texts",len(T),"in %.1f s; a second: short %.0f, over 200 characters %.0f"%(e,*r),flush=True)
elif sys.argv[1]=="cpu":
    L,T,P=parts()
    for m in M: t=time.time(); np.save(f"cpu-{m}.npy",rust(m,T,os.cpu_count())); print(m,len(T),"%.0f s"%(time.time()-t),flush=True)
elif sys.argv[1]=="speed":
    L,T,P=parts(); m="bookclerk-a8m-1"; R=random.Random(1); D=[t for t in T if len(t)>=200]; Q=[t for t in T if len(t)<200]; R.shuffle(D); R.shuffle(Q)
    for lab,X,n in (("short",Q,4000),("over 200 characters",D,1500)):
        for p in (1,os.cpu_count()): Y=(X*8)[:n*p]; t=time.time(); rust(m,Y,p,n); print(lab,"mean characters %.0f"%np.mean([len(y) for y in Y]),"processes",p,"a second %.0f"%(len(Y)/(time.time()-t)),flush=True)
else:
    L,T,P=parts(); d=np.array([described(x["text"]) for x in L]); lg=np.array([lang(x["text"]) for x in L]); rs=np.random.RandomState(0); q=np.concatenate([rs.choice(np.where(d)[0],500,0),rs.choice(np.where(~d)[0],500,0)]); hold=np.ones(len(L),bool); hold[q]=False
    def pack(v): s=np.abs(v).max(1,keepdims=True)/127; return np.round(v/s).astype(np.int8)*s.astype(np.float32)
    pc=lambda c:"mean %.4f, 1st percentile %.4f, least %.4f"%(c.mean(),np.percentile(c,1),c.min())
    for m in M:
        A,B=books(np.load(f"cpu-{m}.npy"),P),books(np.load(f"gpu-{m}.npy"),P); c=(A*B).sum(1); print("##",m); print("  all",pc(c)); print("  described",pc(c[d])); print("  no description",pc(c[~d]))
        print("  by language, mean:",{k:round(float(c[(lg==k)&d].mean()),4) for k in sorted(set(lg[d]))})
        X,Y=unit(pack(A[hold])),unit(pack(B[hold])); Q=A[q]; sx,sy=Q@X.T,Q@Y.T; a,b=np.argsort(-sx,1)[:,:10],np.argsort(-sy,1)[:,:10]
        o=np.array([len(set(u)&set(v)) for u,v in zip(a,b)])/10; print("  ten nearest kept: all %.1f%%, described %.1f%%, no description %.1f%%; nearest unchanged %.1f%%"%(100*o.mean(),100*o[:500].mean(),100*o[500:].mean(),100*(a[:,0]==b[:,0]).mean()))
        loss=np.take_along_axis(sx,a,1).mean(1)-np.take_along_axis(sx,b,1).mean(1); print("  similarity lost by the ten, on the 8-bit corpus: mean %.5f, largest %.5f; tenth against thirtieth place %.4f"%(loss.mean(),loss.max(),(np.sort(sx,1)[:,-10]-np.sort(sx,1)[:,-30]).mean()))
        U=unit(A[hold]); u=np.argsort(-(Q@U.T),1)[:,:10]; print("  for scale: storing the 8-bit vectors as int8 keeps %.1f%%"%(10*np.mean([len(set(x)&set(y)) for x,y in zip(a,u)])))
