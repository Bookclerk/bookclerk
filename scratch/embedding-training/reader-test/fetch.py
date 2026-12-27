import csv,json,time,urllib.request,urllib.parse,os
D=os.path.join(os.path.dirname(os.path.abspath(__file__)),'..','data/')
UA={"User-Agent":"book-research/0.1"}
def get(u):
    for k in range(4):
        try:
            with urllib.request.urlopen(urllib.request.Request(u,headers=UA),timeout=60) as r: return json.load(r)
        except Exception as e: print('retry',k,repr(e)[:120],flush=True); time.sleep(5*2**k)
B=[r for r in csv.DictReader(open(D+'books.csv'))]
def i13(i):
    i=i.strip().zfill(10); c='978'+i[:9]; s=sum(int(x)*(3 if k%2 else 1) for k,x in enumerate(c)); return c+str((10-s%10)%10)
want={}
for b in B:
    if b['isbn'].strip():
        try: want[i13(b['isbn'])]=b['book_id']
        except ValueError: pass
print('isbns',len(want),flush=True)
key={}; L=list(want)
for i in range(0,len(L),40):
    q='isbn:('+' OR '.join(L[i:i+40])+')'
    r=get('https://openlibrary.org/search.json?'+urllib.parse.urlencode({'q':q,'fields':'key,isbn','limit':80})); time.sleep(1)
    for d in (r or {}).get('docs',[]):
        for x in d.get('isbn',[]):
            if x in want: key.setdefault(want[x],d['key'])
    if i%800==0: print(i,len(key),flush=True)
json.dump(key,open(D+'keys.json','w'))
W=sorted(set(key.values())); out={}
for i in range(0,len(W),50):
    r=get('https://openlibrary.org/api/get_many?'+urllib.parse.urlencode({'keys':json.dumps(W[i:i+50])})); time.sleep(1)
    out.update((r or {}).get('result',{}))
    if i%1000==0: print('w',i,len(out),flush=True)
json.dump(out,open(D+'works.json','w')); print('done',len(out), sum(1 for v in out.values() if v.get('description')))
