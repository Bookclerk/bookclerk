"""Tunes the smaller teacher, Harrier 0.6b, on catalog links: tune_teacher.py <tag> [steps] [weight of old books' own text]

Low-rank changes to every projection, merged at the end into models/t-<tag>.pt. Pairs that must be close: two descriptions of
one work, a search phrase and its book, a title or description and its translation, an old book's description and its own
passages (books of data/held.json left out). To keep genre, its similarities on other catalog books are held to the average
of both untuned teachers. Every text carries the instruction the teachers' stored vectors were made with. No author of --drop."""
import re, sys
from gpu import *
import torch.nn.functional as F, torch.nn as nn, torch.utils.checkpoint
TAG = sys.argv[1]; STEPS = int(sys.argv[2]) if len(sys.argv) > 2 else 1500; WO = float(sys.argv[3]) if len(sys.argv) > 3 else 1.0; PR = INSTRS["genre"]; guard()
DROP = set(json.load(open("data/drop-authors.json"))); HELD = set(json.load(open("data/held.json"))); L = lambda f: map(json.loads, open(f))
SD = [x for x in L("data/second.jsonl") if x["g"] not in DROP]; PH = [x for x in L("data/phrases.jsonl") if x["g"] not in DROP]; XP = [x for x in L("data/pairs.jsonl") if x["g"] not in DROP]; XT, XD = [x for x in XP if x["kind"] == "title"], [x for x in XP if x["kind"] == "desc"]
cut = lambda t: re.split(r"\W*\b(?:Summary|Introduction|Description|Dedicated proof)\b[- ](?:by|listen)", t)[0]
OW = [{"g": d["authors"][0], "text": cut(d["text"]), "passages": d["passages"]} for f in ("pg_passages", "own_passages") for d in L(f"data/{f}.jsonl") if d["text"] and len(d["passages"] or []) > 3 and d["gutenberg"] not in HELD and not DROP & set(d["authors"])]
n = 200000; TR = []
for i, l in enumerate(open("data/train.jsonl")):
    if i == n: break
    d = json.loads(l); TR.append(None if DROP & set(d["authors"]) else d["text"])
use = np.array([i for i, t in enumerate(TR) if t]); TV = [np.load(f"vec/t-{t}-train.npy", mmap_mode="r") for t in ("h06", "q4")]; print("second", len(SD), "phrases", len(PH), "titles", len(XT), "translated", len(XD), "old books", len(OW), "kept to", len(use), flush=True)
st = load_gpu("microsoft/harrier-oss-v1-0.6b", "bf16"); net = st[0].auto_model; [p.requires_grad_(False) for p in net.parameters()]
class Low(nn.Module):
    def __init__(s, l, r=32): super().__init__(); s.l = l; s.a = nn.Parameter(torch.randn(l.in_features, r, device="cuda") / r ** 0.5 * 0.1); s.b = nn.Parameter(torch.zeros(r, l.out_features, device="cuda"))
    def forward(s, x): return s.l(x) + (x @ s.a.to(x.dtype)) @ s.b.to(x.dtype)
for m in list(net.modules()):
    for k, c in list(m.named_children()):
        if isinstance(c, nn.Linear) and k.endswith("_proj"): setattr(m, k, Low(c))
P = [p for p in net.parameters() if p.requires_grad]; print("trained numbers", sum(p.numel() for p in P), flush=True); assert P
net.gradient_checkpointing_enable(gradient_checkpointing_kwargs={"use_reentrant": False})
def enc(T, m):
    T = [PR + t for t in T]; st.max_seq_length = m + 24; order = np.argsort([len(t) for t in T], kind="stable"); out = []
    for i in range(0, len(T), 16): f = st.preprocess([T[j] for j in order[i:i + 16]]) if hasattr(st, "preprocess") else st.tokenize([T[j] for j in order[i:i + 16]]); out.append(F.normalize(st({k: v.cuda() if hasattr(v, "cuda") else v for k, v in f.items()})["sentence_embedding"].float(), dim=1))
    return torch.cat(out)[torch.from_numpy(np.argsort(order)).cuda()]
def emb(T): st.max_seq_length = 512; net.eval(); return embed_gpu(st, T, PR, 24000)
Y2 = list({x["work"]: x for x in L("data/second-dev.jsonl")}.values()); XV = [x for x in L("data/pairs-dev.jsonl") if x["kind"] == "desc"][:700]; PV = [json.loads(l) for l in open("data/phrases-dev.jsonl")]
def look():
    f = lambda A, B: round(100 * float(np.mean(np.argmax(emb(A) @ emb(B).T, 1) == np.arange(len(A)))), 1)
    return {"second description": f([x["a"].split("\n", 1)[-1] for x in Y2], [x["b"] for x in Y2]), "other language": f([x["a"] for x in XV], [x["b"] for x in XV]), "phrase to book, 1000": f([x["phrases"][0] for x in PV], [x["text"] for x in PV]), "dev genre": round(100 * (lambda V: dev_score(V @ V.T))(emb([x["text"] for x in DEV])), 1)}
LS = {}; print("before", json.dumps(look()), flush=True); r = np.random.default_rng(0); torch.manual_seed(0); opt = torch.optim.AdamW(P, lr=2e-4, weight_decay=0.01); sch = torch.optim.lr_scheduler.OneCycleLR(opt, 2e-4, total_steps=STEPS, pct_start=0.1); t0 = time.time()
def pick(X, m):
    out, seen = [], set()
    while len(out) < m:
        d = X[r.integers(len(X))]
        if d["g"] not in seen: out.append(d); seen.add(d["g"])
    return out
def nce(U, V): S = U @ V.T / 0.05; y = torch.arange(len(U), device="cuda"); return (F.cross_entropy(S, y) + F.cross_entropy(S.T, y)) / 2
notitle = lambda t: t if r.random() < 0.5 else t.split("\n", 1)[-1]
for step in range(1, STEPS + 1):
    net.train(); ls = {}
    def back(k, w, l): (w * l).backward(); ls[k] = round(l.item(), 3)
    D = pick(SD, 32); back("second", 1, nce(enc([notitle(d["a"]) for d in D], 256), enc([d["b"] for d in D], 256)))
    turn = step % 4 if WO else step % 2 * 2  # own text twice in four steps, phrases and translations once each
    if turn == 0: D = pick(PH, 48); back("phrase", 0.3, nce(enc([d["phrases"][r.integers(len(d["phrases"]))] for d in D], 48), enc([d["text"] for d in D], 256)))
    if turn == 2: D = pick(XT, 64); back("title", 0.5, nce(enc([d["a"] for d in D], 96), enc([d["b"] for d in D], 96)))
    if turn == 2: D = pick(XD, 32); back("translated", 0.5, nce(enc([d["a"] for d in D], 256), enc([d["b"] for d in D], 256)))
    if WO and turn % 2: D = pick(OW, 32); C = F.normalize(enc([d["passages"][h][:1800] for d in D for h in r.choice(len(d["passages"]), 3, replace=False)], 256).view(32, 3, -1).mean(1), dim=1); back("own", WO, nce(enc([notitle(d["text"]) for d in D], 256), C))
    k = r.choice(use, 64, replace=False); T = sum((lambda x: x @ x.T)(F.normalize(torch.from_numpy(np.asarray(v[np.sort(k)], np.float32)).cuda(), dim=1)) for v in TV) / 2; E = enc([TR[i] for i in np.sort(k)], 256); eye = torch.eye(64, dtype=torch.bool, device="cuda")
    back("keep", 1, F.kl_div(F.log_softmax((E @ E.T / 0.03).masked_fill(eye, -1e4), 1), F.softmax((T / 0.03).masked_fill(eye, -1e4), 1), reduction="batchmean"))
    torch.nn.utils.clip_grad_norm_(P, 1.0); opt.step(); sch.step(); opt.zero_grad()
    if step % 20 < 4: LS = {**(LS if step % 20 else {}), **ls}
    if step % 20 == 3: print("step", step, LS, "%.0fs" % (time.time() - t0), flush=True); guard()
    if step % 500 == 0 and step < STEPS: print("at", step, json.dumps(look()), flush=True)
print("after", json.dumps(look()), flush=True)
for m in list(net.modules()):
    for k, c in list(m.named_children()):
        if isinstance(c, Low): c.l.weight.data = (c.l.weight.data.float() + (c.a @ c.b).T).to(c.l.weight.dtype); setattr(m, k, c.l)
print("merged", json.dumps(look()), flush=True); torch.save({k: v.half() for k, v in net.state_dict().items()}, f"models/t-{TAG}.pt"); print("TEACHER-DONE", TAG)
