import sys, json, time, argparse, numpy as np, torch, torch.nn.functional as F
from common import *
p = argparse.ArgumentParser()
p.add_argument("--tag", required=True); p.add_argument("--init", default="bekko")
p.add_argument("--wt", type=float, default=1.0); p.add_argument("--ws", type=float, default=0.0)
p.add_argument("--wp", type=float, default=0.0); p.add_argument("--wa", type=float, default=0.0)
p.add_argument("--tt", type=float, default=0.03); p.add_argument("--ts", type=float, default=0.05)
p.add_argument("--lr", type=float, default=1e-4); p.add_argument("--epochs", type=int, default=3)
p.add_argument("--bs", type=int, default=64); p.add_argument("--n", type=int, default=0); p.add_argument("--maxlen", type=int, default=320)
a = p.parse_args(); torch.set_num_threads(4); torch.manual_seed(0)
st = load(*BEKKO) if a.init == "bekko" else load("hotchpotch/bekko-embedding-v1-a8m-pt")
tok, net = st.tokenizer, st[0].auto_model
for q in net.embeddings.parameters(): q.requires_grad = False
def enc(texts, maxlen=512):
    b = tok(texts, padding=True, truncation=True, max_length=maxlen, return_tensors="pt")
    h = net(**b).last_hidden_state; m = b["attention_mask"].unsqueeze(-1).to(h.dtype)
    return F.normalize((h * m).sum(1) / m.sum(1), dim=-1)
def embed_all(texts, bs=32):
    net.eval(); order = np.argsort([-len(t) for t in texts]); out = np.zeros((len(texts), 384), np.float32)
    with torch.inference_mode():
        for i in range(0, len(texts), bs):
            idx = order[i:i+bs]; out[idx] = enc([texts[j] for j in idx]).numpy()
    return out
o, ET = eval_books(); dev = json.load(open("dev.json")); DT = [r["text"] for r in dev]
ml = json.load(open("works_ml.json"))
def knn(V, lab, au):
    S = V @ V.T; np.fill_diagonal(S, -9)
    idx = {}
    for i, s in enumerate(au):
        for x in s: idx.setdefault(x, []).append(i)
    for g in idx.values():
        for i in g:
            for j in g: S[i, j] = -9
    Tn = np.argsort(-S, 1)[:, :10]; return float(np.mean(lab[Tn] == lab[:, None]))
def evaluate():
    r = {}
    Vd = embed_all(DT); r["dev_knn"] = round(knn(Vd, np.array([x["label"] for x in dev]), [set(x["authors"]) for x in dev]), 4)
    Ve = embed_all(ET); r.update({"test_" + k: v for k, v in score(Ve, o).items()})
    Vs = embed_all([x["title"] + "\n" + ", ".join(x["authors"]) for x in o]); r["test_listing_r1"] = round(float(np.mean(np.argmax(Vs @ Ve.T, 1) == np.arange(len(o)))), 4)
    for L in ("de", "es", "fr"):
        W = [w for w in ml if "en" in w["titles"] and L in w["titles"] and w["titles"]["en"].lower() != w["titles"][L].lower()]
        A_, B_ = embed_all([w["titles"]["en"] for w in W]), embed_all([w["titles"][L] for w in W])
        r[f"title_en_{L}_r1"] = round(float(np.mean(np.argmax(A_ @ B_.T, 1) == np.arange(len(W)))), 4)
    return r, Ve
if a.epochs == 0:
    r, Ve = evaluate(); print(a.tag, json.dumps(r), flush=True); np.save(f"eval-{a.tag}.npy", Ve); sys.exit()
tr = json.load(open("train.json")); Tt = torch.tensor(np.load("t-h270-train.npy").astype(np.float32))
if a.n: tr, Tt = tr[:a.n], Tt[:a.n]
N = len(tr)
if a.ws:
    from collections import Counter
    df = Counter(s for r_ in tr for s in r_["subjects"]); vocab = {s: i for i, s in enumerate(s for s, c in df.items() if 2 <= c <= N // 20)}
    idf = {s: np.log(N / df[s]) for s in vocab}
    def subj(rows):
        M = torch.zeros(len(rows), len(vocab))
        for i, r_ in enumerate(rows):
            for s in r_["subjects"]:
                if s in vocab: M[i, vocab[s]] = idf[s]
        return F.normalize(M, dim=-1)
if a.wa:
    A0 = torch.tensor(embed_all([r_["text"] for r_ in tr]))
opt = torch.optim.AdamW([q for q in net.parameters() if q.requires_grad], lr=a.lr, weight_decay=0.01)
steps = a.epochs * (N // a.bs); sched = torch.optim.lr_scheduler.OneCycleLR(opt, a.lr, total_steps=steps, pct_start=0.1)
def kl(S, Tm, ts, tt):
    eye = torch.eye(len(S), dtype=torch.bool); S = (S / ts).masked_fill(eye, -1e4); Tm = (Tm / tt).masked_fill(eye, -1e4)
    return F.kl_div(F.log_softmax(S, 1), F.softmax(Tm, 1), reduction="batchmean")
g = torch.Generator().manual_seed(0); step = 0; t0 = time.time()
for ep in range(a.epochs):
    net.train(); perm = torch.randperm(N, generator=g)
    for i in range(0, N - a.bs + 1, a.bs):
        idx = perm[i:i+a.bs]; rows = [tr[j] for j in idx]
        E = enc([r_["text"] for r_ in rows], a.maxlen); S = E @ E.T; loss = 0
        for d in (384, 128):
            Ed = F.normalize(E[:, :d], dim=-1); Sd = Ed @ Ed.T
            if a.wt: loss = loss + a.wt * kl(Sd, Tt[idx] @ Tt[idx].T, a.ts, a.tt) / 2
            if a.ws:
                G = subj(rows); loss = loss + a.ws * kl(Sd, G @ G.T, a.ts, 0.1) / 2
        if a.wp:
            Es = enc([r_["short"] for r_ in rows], 64); L = Es @ E.T / 0.05
            loss = loss + a.wp * (F.cross_entropy(L, torch.arange(len(rows))) + F.cross_entropy(L.T, torch.arange(len(rows)))) / 2
        if a.wa: loss = loss + a.wa * (1 - (E * A0[idx]).sum(1)).mean()
        opt.zero_grad(); loss.backward(); torch.nn.utils.clip_grad_norm_(net.parameters(), 1.0); opt.step(); sched.step(); step += 1
        if step % 20 == 0: print(f"ep {ep} step {step}/{steps} loss {loss.item():.4f} {time.time()-t0:.0f}s", flush=True)
    if ep == a.epochs - 1: r, Ve = evaluate(); print(a.tag, "epoch", ep + 1, json.dumps(r), flush=True)
np.save(f"eval-{a.tag}.npy", Ve); torch.save(net.state_dict(), f"model-{a.tag}.pt")
