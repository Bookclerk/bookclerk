"""Rows of two reports side by side, matched on table header and label cells: cmp.py A B [--all]"""
import re,sys
num=lambda s: re.fullmatch(r"[-+]?[\d.,]+%?( \([-\d.]+%?\))?|n/a|-|—",s) is not None
def rd(p):
    T=[];h=None;prev=None
    for l in open(p,errors="ignore"):
        l=l.rstrip("\n"); i=l.find("| ")
        if i<0 or not l.endswith("|"): h=None; prev=l if l.strip() else prev; continue
        c=[t.strip() for t in l[i:].strip("|").split("|")]
        if h is None: h=c; n={}; T.append((h,[],prev)); continue
        if all(set(t)<=set("-: ") for t in c): continue
        T[-1][1].append(c)
    return T
A,B=rd(sys.argv[1]),rd(sys.argv[2]); flt=sys.argv[3] if len(sys.argv)>3 else ""
used=set()
for h,ra,cap in A:
    j=next((k for k,(g,_,_) in enumerate(B) if k not in used and g==h),None)
    print("\n@@",(cap or "")[:150]); print("|"," | ".join(h),"|")
    if j is None: print("(no match)"); continue
    used.add(j); rb=B[j][1]; key=lambda c,k: tuple(x for i,x in enumerate(c) if i<k)
    k=1
    while k<len(h) and any(not num(c[k]) for c in ra if k<len(c)): k+=1
    m={}
    for c in rb: m.setdefault(key(c,k),[]).append(c)
    for c in ra:
        if flt and not re.search(flt," ".join(c)): continue
        q=m.get(key(c,k)); d=q.pop(0) if q else None
        print("|"," | ".join(s if (d and s==t) else f"{s} > {t}" for s,t in zip(c,d or ["?"]*len(c))),"|")
