import csv,json,re,html,os,sys,time,glob,numpy as np,onnxruntime as ort
from tokenizers import Tokenizer
from concurrent.futures import ThreadPoolExecutor
D=os.path.join(os.path.dirname(os.path.abspath(__file__)),'..','data/')
P=glob.glob(os.path.expanduser('~/.cache/huggingface/hub/models--hotchpotch--bekko-embedding-v1-a8m/snapshots/*/'))[0]
keys=json.load(open(D+'keys.json')); W=json.load(open(D+'works.json'))
def plain(d): return ' '.join(html.unescape(re.sub(r'<[^>]*>',' ',d or '')).split())
ids,T=[],[]
for b in csv.DictReader(open(D+'books.csv')):
    w=W.get(keys.get(b['book_id'],'')); 
    if not w: continue
    d=w.get('description'); d=d.get('value') if isinstance(d,dict) else d
    if not isinstance(d,str) or len(d)<80: continue
    ids.append(int(b['book_id'])-1); T.append(b['title']+'\n'+plain(d)[:1600])
print('books with a description',len(ids),flush=True)
tk=Tokenizer.from_file(P+'tokenizer.json'); 
E=[tk.encode(t).ids for t in T]; E=[e if len(e)<=512 else e[:511]+e[-1:] for e in E]; order=np.argsort([-len(e) for e in E])
s=ort.InferenceSession(P+'onnx/model.onnx'); names=[i.name for i in s.get_inputs()]; print(names,[o.name for o in s.get_outputs()])
V=np.zeros((len(T),384),np.float32); t=time.time()
for i in range(0,len(T),16):
    ix=order[i:i+16]; L=max(len(E[j]) for j in ix); a=np.zeros((len(ix),L),np.int64); m=np.zeros_like(a)
    for r,j in enumerate(ix): a[r,:len(E[j])]=E[j]; m[r,:len(E[j])]=1
    f={'input_ids':a,'attention_mask':m}
    if 'token_type_ids' in names: f['token_type_ids']=np.zeros_like(a)
    o=s.run(None,f)[0]
    v=(o*m[...,None]).sum(1)/m.sum(1,keepdims=True) if o.ndim==3 else o
    V[ix]=v/np.linalg.norm(v,axis=1,keepdims=True)
    if i%800==0: print(i,round(time.time()-t),flush=True)
print('seconds',time.time()-t); np.savez(D+'bekko.npz',ids=np.array(ids),V=V)
