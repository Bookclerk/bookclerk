import json,numpy as np,check64 as c
L=json.load(open("vec/books.json")); R={r["item"]:r for r in map(json.loads,open("../transcripts/library.jsonl"))}
P=[p["text"][:1800] for b in L for p in R[b["item"]]["passages"]]
D=[c.T.encode(b["text"]).ids for b in L]; Q=[c.T.encode(x).ids for x in P[::24]]; print(len(D),len(Q))
for t in ("stock8","best300k","second1m","second1m-keep2"):
    for n,X in (("descriptions",D),("transcript passages",Q)):
        c.X=X; s=(c.run(f"onnx/{t}-float.onnx")*c.run(f"onnx/{t}-int8.onnx")).sum(1); print(t,n,"mean %.4f least %.4f"%(s.mean(),s.min()),flush=True)
