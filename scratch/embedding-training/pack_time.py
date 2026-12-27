import json,os,subprocess,sys,time,statistics as st
B=os.path.expanduser("~/Projects/bookclerk-embed-train/"); L=json.load(open(B+"embed/vec/books.json"))
T=[b["text"] for b in sorted(L,key=lambda b:b["item"])][:220]; page=[t.split("\n")[0][:120] for t in T[:25]]
sets={"load and 1 short text":page[:1],"load and 25 titles":page,"load and 20 descriptions":T[:20],"load and 220 descriptions":T}
R={}
for rep in range(9):
    for m in (("bekko-a8m","bookclerk-a8m-1") if rep%2 else ("bookclerk-a8m-1","bekko-a8m")):
        for n,x in sets.items():
            if n.endswith("220 descriptions") and rep>2: continue
            t=time.perf_counter(); p=subprocess.Popen([B+"pack-build/target/release/examples/embed",B+"pack-build/out",m],stdin=subprocess.PIPE,stdout=subprocess.DEVNULL); p.stdin.write(json.dumps([{"text":q} for q in x]).encode()); p.stdin.close(); _,s,u=os.wait4(p.pid,0); p.returncode=s; assert s==0
            R.setdefault((n,m),[]).append((time.perf_counter()-t,u.ru_maxrss/1024))
for (n,m),v in sorted(R.items()): print(f"{n:28s} {m:16s} median {1000*st.median(a for a,_ in v):7.0f} ms (best {1000*min(a for a,_ in v):.0f}) | peak {st.median(b for _,b in v):.0f} MiB | {len(v)} runs")
