import csv,sys,os,numpy as np,scipy.sparse as sp
D=os.path.join(os.path.dirname(os.path.abspath(__file__)),'..','data/')
z=np.load(D+sys.argv[2]); ids=z['ids']; V=z['V'].astype(np.float64); V=V-V.mean(0); V/=np.linalg.norm(V,axis=1,keepdims=True); m=len(ids)
mp=np.full(10000,-1); mp[ids]=np.arange(m)
a=np.load(D+'r.npy'); a=a[a[:,2]>=4]; U=a[:,0]-1; I=mp[a[:,1]-1]; U,I=U[I>=0],I[I>=0]
X=sp.csr_matrix((np.ones(len(U)),(U,I)),shape=(53424,m)); X.data[:]=1
au=[r['authors'].split(',')[0].strip() for r in csv.DictReader(open(D+'books.csv'))]; au=np.array([au[i] for i in ids]); _,au=np.unique(au,return_inverse=True)
seed=int(sys.argv[1]); rng=np.random.default_rng(seed)
# cold split by author: books of these authors never appear in training pairs
A=rng.permutation(au.max()+1); ca=set(A[:len(A)//5].tolist()); cold=np.array([x in ca for x in au]); warm=~cold
cnt=np.asarray(X.sum(1)).ravel(); ok=np.where(cnt>=20)[0]; rng.shuffle(ok); test,train=ok[:1000],ok[1000:]
pop=np.asarray(X.sum(0)).ravel()
Q=[]
for u in test:
    it=X[u].indices.copy(); rng.shuffle(it); w=it[warm[it]]; c=it[cold[it]]; k=max(1,len(w)//5)
    Q.append((w[k:],w[:k],c))
def ev(score,name):
    out=[]
    r1,r2,r3=[],[],[]
    for s,h,c in Q:
        if len(s)<5: continue
        y=score(s)
        a1=y.copy(); a1[cold]=-1e9; a1[s]=-1e9; b=np.argpartition(-a1,20)[:20]; r1.append(np.isin(b,h).sum()/min(20,len(h)))
        kn=np.isin(au,au[s]); hn=h[~kn[h]]
        if len(hn): a2=a1.copy(); a2[kn]=-1e9; b=np.argpartition(-a2,20)[:20]; r2.append(np.isin(b,hn).sum()/min(20,len(hn)))
        if len(c): a3=y.copy(); a3[warm]=-1e9; b=np.argpartition(-a3,20)[:20]; r3.append(np.isin(b,c).sum()/min(20,len(c)))
    print(f"seed {seed} {name:44s} known books {np.mean(r1):.3f} | authors new to the reader {np.mean(r2):.3f} | books with no taste data {np.mean(r3):.3f}",flush=True)
print('books',m,'cold',cold.sum())
ev(lambda s:pop.astype(float),'popularity'); G=V@V.T
ev(lambda s:G[s].sum(0),'Bekko, mean of liked')
ev(lambda s:np.partition(G[s],-5,axis=0)[-5:].sum(0),'Bekko, 5 nearest liked')
def sets(n,noise):
    R,C=[],[]; p=pop/pop.sum()
    for r,u in enumerate(train[:n]):
        it=X[u].indices; it=rng.choice(it,50,replace=False) if len(it)>50 else it
        if noise: it=np.unique(np.concatenate([it[rng.random(len(it))<.8],rng.choice(m,rng.binomial(20,.5),p=p)]))
        it=it[warm[it]]; R+=[r]*len(it); C+=it.tolist()
    return sp.csr_matrix((np.ones(len(R)),(R,C)),shape=(n,m))
z0=lambda y:(y-y[warm].mean())/(y[warm].std()+1e-9)

# What contributed profiles add, by what a patron sends. Lists and vectors come from the same noised sets.
from sklearn.cluster import KMeans
import warnings; warnings.filterwarnings("ignore")
n=int(sys.argv[3]); S=sets(n,True); S=S[np.asarray(S.sum(1)).ravel()>=5]; n=S.shape[0]; Vw=V[warm]; P=np.linalg.inv(Vw.T@Vw+(len(Vw)/384)*.3*np.eye(384)); gs=G[np.ix_(warm,warm)].std()
unit=lambda x:x/np.maximum(np.linalg.norm(x,axis=1,keepdims=True),1e-9)
def layer(R):
    M=P@R@P; M=(M+M.T)/2; H=V@M@V.T; return H/H[np.ix_(warm,warm)].std()+.5*G/gs
C=np.asarray((S.T@S).todense()); f=np.asarray(S.sum(0)).ravel(); np.fill_diagonal(C,0); C[C<20]=0; N=C/np.sqrt(np.maximum(np.outer(f,f),1)); B=layer(Vw.T@N[np.ix_(warm,warm)]@Vw)
ev(lambda s:N[s].sum(0)+1e-9*pop,f'{n} lists: books liked together (20 or more)'); ev(lambda s:z0(N[s].sum(0))+z0(B[s].sum(0)),f'{n} lists: and a learned layer')
one=unit(S@V); K=[]; own=[]
for r in range(n):
    it=S[r].indices; k=min(3,len(it)//4) or 1; km=KMeans(k,n_init=1,random_state=0).fit(V[it]); K.append(unit(km.cluster_centers_)); own+=[r]*k
K=np.concatenate(K); own=np.array(own); mu=one.mean(0)
def near(X,who,name):
    def f(s):
        q=unit(V[s].mean(0,keepdims=True))[0]; w=np.exp(((one-mu)@(q-mu))/.05-((one-mu)@(q-mu)).max()/.05); return z0((w[who]@X)@V.T)+z0(np.partition(G[s],-5,axis=0)[-5:].sum(0))
    ev(f,name)
near(one,np.arange(n),f'{n} vectors, one each: patrons most alike'); near(K,own,f'{n} vectors, up to three each: patrons alike')
B1=layer((one-mu).T@(one-mu)/n*1.); ev(lambda s:B1[s].sum(0),f'{n} vectors, one each: learned layer')
A=np.zeros((n,384)); np.add.at(A,own,K); R3=A.T@A-K.T@K; B3=layer(R3); ev(lambda s:B3[s].sum(0),f'{n} vectors, three each: learned layer')
ev(lambda s:z0(np.partition(G[s],-5,axis=0)[-5:].sum(0))+z0(np.log1p(f)),f'{n} counts only: how many liked each book')
