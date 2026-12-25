"""Student training on the GPU: train.py's loss (teacher similarity at 384 and 128 numbers, short/long pair)
over data/train.jsonl, with one or more teachers averaged as similarity matrices, and Wikidata genres as an
optional graded target on a batch of their own (few works have them). Results go to runs.jsonl."""
import argparse, collections, torch.nn.functional as F
from gpu import *
p = argparse.ArgumentParser(); A = p.add_argument
A("--tag", required=True); A("--teachers", default=""); A("--wt", type=float, default=1.0); A("--wp", type=float, default=0.3); A("--wg", type=float, default=0.0); A("--gbs", type=int, default=128)
A("--tt", type=float, default=0.03); A("--ts", type=float, default=0.05); A("--lr", type=float, default=1e-4); A("--epochs", type=int, default=3); A("--bs", type=int, default=256)
A("--n", type=int, default=0); A("--maxlen", type=int, default=320); A("--final", action="store_true", help="also score the test sets"); A("--init", default=""); A("--seed", type=int, default=0)
a = p.parse_args(); torch.manual_seed(a.seed); np.random.seed(a.seed); guard()
st = SentenceTransformer(BEKKO[0], revision=BEKKO[1], device="cuda", model_kwargs={"dtype": torch.float32}); tok, net = st.tokenizer, st[0].auto_model
if a.init: net.load_state_dict(torch.load(a.init, map_location="cuda"))
for q in net.embeddings.parameters(): q.requires_grad = False
if a.bs > 256: net.gradient_checkpointing_enable()
def enc(texts, maxlen=512):
    b = tok(texts, padding=True, truncation=True, max_length=maxlen, return_tensors="pt").to("cuda")
    with torch.autocast("cuda", torch.bfloat16): h = net(**b).last_hidden_state
    m = b["attention_mask"].unsqueeze(-1).float(); return F.normalize((h.float() * m).sum(1) / m.sum(1), dim=-1)
def enc_batch(texts, maxlen, chunk=128):
    """A training batch in chunks of like length, so short texts are not padded to the longest; same vectors, less memory."""
    order = np.argsort([len(t) for t in texts], kind="stable"); E = torch.cat([enc([texts[j] for j in order[i:i + chunk]], maxlen) for i in range(0, len(order), chunk)])
    return E[torch.from_numpy(np.argsort(order)).cuda()]
def embed_all(T):
    net.eval(); out = np.zeros((len(T), 384), np.float32)
    with torch.inference_mode():
        for idx in batches(T, 160000): out[idx] = enc([T[j] for j in idx]).cpu().numpy()
    return out
def kl(S, Tm, ts, tt):
    eye = torch.eye(len(S), dtype=torch.bool, device=S.device)
    return F.kl_div(F.log_softmax((S / ts).masked_fill(eye, -1e4), 1), F.softmax((Tm / tt).masked_fill(eye, -1e4), 1), reduction="batchmean")
def distil(E, Tm, tt): return sum(kl(Ed @ Ed.T, Tm, a.ts, tt) for Ed in (F.normalize(E[:, :d], dim=-1) for d in (384, 128))) / 2
def both(V, f): return f(V), f(V[:, :128] / np.linalg.norm(V[:, :128], axis=1, keepdims=True))
def evaluate(final):
    r = {}; r["dev_knn"], r["dev_knn_128"] = both(embed_all([x["text"] for x in DEV]), lambda V: dev_score(V @ V.T))
    if not final: return r
    o, ET = eval_books(); Ve = embed_all(ET); r.update({"test_" + k: v for k, v in score(Ve, o).items()})
    r["test_seed5_p10_128"] = score(Ve[:, :128] / np.linalg.norm(Ve[:, :128], axis=1, keepdims=True), o)["seed5_p10"]
    Vs = embed_all([x["title"] + "\n" + ", ".join(x["authors"]) for x in o]); r["test_listing_r1"] = round(float(np.mean(np.argmax(Vs @ Ve.T, 1) == np.arange(len(o)))), 4)
    ml = json.load(open("works_ml.json"))
    for L in ("de", "es", "fr"):
        W = [w for w in ml if "en" in w["titles"] and L in w["titles"] and w["titles"]["en"].lower() != w["titles"][L].lower()]
        X, Y = embed_all([w["titles"]["en"] for w in W]), embed_all([w["titles"][L] for w in W]); r[f"title_en_{L}_r1"] = round(float(np.mean(np.argmax(X @ Y.T, 1) == np.arange(len(W)))), 4)
    r.update(wiki_score(embed_all(wiki_texts()))); return r
def save(r, **x): open("runs.jsonl", "a").write(json.dumps({**vars(a), **x, **r}) + "\n"); print(a.tag, json.dumps({**x, **r}), flush=True)
if a.epochs == 0: save(evaluate(True)); raise SystemExit
def read(split, n):
    out = []
    with open(f"data/{split}.jsonl") as f:
        for line in f:
            d = json.loads(line); out.append((d["text"], d["short"], d["wd_genres"]))
            if len(out) == n: break
    return out
def teachers(split): return [np.load(f"vec/t-{t}-{split}.npy", mmap_mode="r") for t in a.teachers.split(",")]
def target(Ts, idx):
    s = np.sort(idx); back = np.argsort(np.argsort(idx)); Tm = 0
    for T in Ts: X = F.normalize(torch.from_numpy(T[s][back].astype(np.float32)).cuda(), dim=-1); Tm = Tm + X @ X.T
    return Tm / len(Ts)
TT, VT = teachers("train"), teachers("val"); n = min([len(T) for T in TT] + ([a.n] if a.n else [])); tr = read("train", n); N = len(tr); va = read("val", min([len(T) for T in VT] + [5120]))
for t in a.teachers.split(","):
    if int(open(f"vec/t-{t}-train.npy.done").read()) < N: raise SystemExit(f"teacher {t} has fewer than {N} rows saved")
def val_loss():
    net.eval()
    with torch.inference_mode(): return round(float(np.mean([distil(enc([va[j][0] for j in range(i, i + 256)], a.maxlen), target(VT, np.arange(i, i + 256)), a.tt).item() for i in range(0, len(va) - 255, 256)])), 4)
if a.wg:
    gi = np.array([i for i, r in enumerate(tr) if r[2]]); df = collections.Counter(g for i in gi for g in set(tr[i][2])); vocab = {g: k for k, g in enumerate(g for g, c in df.items() if c >= 5)}
    gi = np.array([i for i in gi if any(g in vocab for g in tr[i][2])]); idf = {g: np.log(len(gi) / df[g]) for g in vocab}; print("works with genres", len(gi), "genres", len(vocab), flush=True)
    def gmat(idx):
        M = torch.zeros(len(idx), len(vocab))
        for k, i in enumerate(idx):
            for g in tr[i][2]:
                if g in vocab: M[k, vocab[g]] = idf[g]
        return F.normalize(M.cuda(), dim=-1)
opt = torch.optim.AdamW([q for q in net.parameters() if q.requires_grad], lr=a.lr, weight_decay=0.01)
steps = a.epochs * (N // a.bs); sched = torch.optim.lr_scheduler.OneCycleLR(opt, a.lr, total_steps=steps, pct_start=0.1)
g = np.random.RandomState(a.seed); step = 0; t0 = time.time(); print(a.tag, "rows", N, "steps", steps, "start val", val_loss(), flush=True)
for ep in range(a.epochs):
    net.train(); perm = g.permutation(N)
    for i in range(0, N - a.bs + 1, a.bs):
        idx = perm[i:i + a.bs]; E = enc_batch([tr[j][0] for j in idx], a.maxlen); loss = a.wt * distil(E, target(TT, idx), a.tt)
        if a.wp:
            L = enc([tr[j][1] for j in idx], 64) @ E.T / 0.05; y = torch.arange(len(idx), device="cuda"); loss = loss + a.wp * (F.cross_entropy(L, y) + F.cross_entropy(L.T, y)) / 2
        opt.zero_grad(); loss.backward()
        if a.wg:  # its own backward pass: the gradients add up to the same sum, and only one batch is held in memory
            k = g.choice(gi, a.gbs, replace=False); G = gmat(k); (a.wg * distil(enc_batch([tr[j][0] for j in k], a.maxlen, 64), G @ G.T, 0.1)).backward()
        torch.nn.utils.clip_grad_norm_(net.parameters(), 1.0); opt.step(); sched.step(); step += 1
        if step % 200 == 0:
            print(f"ep {ep} step {step}/{steps} loss {loss.item():.4f} {step * a.bs / (time.time() - t0):.0f} texts/s", flush=True); guard()
    last = ep == a.epochs - 1; save(evaluate(last and a.final), epoch=ep + 1, rows=N, val_kl=val_loss(), seconds=round(time.time() - t0)); net.train()
torch.save(net.state_dict(), f"models/{a.tag}.pt")
