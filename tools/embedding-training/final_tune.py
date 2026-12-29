"""The last step of a model, on this machine: a description against its own transcript passages, on the books of data/own-split.json
that are not held out: final_tune.py <start.pt> <tag> [steps] [anchor weight] [seed] [weight of translated pairs]. Prints scores before and after; no text."""

import itertools, sys
from gpu import *
import torch.nn.functional as F

START, TAG = sys.argv[1:3]
STEPS = int(sys.argv[3]) if len(sys.argv) > 3 else 150
KEEP = float(sys.argv[4]) if len(sys.argv) > 4 else 40
SEED = int(sys.argv[5]) if len(sys.argv) > 5 else 0
WX = float(sys.argv[6]) if len(sys.argv) > 6 else 0
src = open("lib_score.py").read()
Z = dict(globals())
exec(compile(src[: src.index('print("books"')], "lib_score.py", "exec"), Z)
B, A, N, q, has, genre, series, ci = (
    Z[k] for k in ("B", "A", "N", "q", "has", "genre", "series", "ci")
)
sp = json.load(open("data/own-split.json"))
H = set(sp["held"])
held = np.array([b["item"] in H for b in B])
tr = np.where(~held)[0]
assert len(H) == held.sum() and not {a for i in tr for a in B[i]["authors"]} & {
    a for i in np.where(held)[0] for a in B[i]["authors"]
}
print("train on", len(tr), "held out", int(held.sum()), flush=True)
X = [b["text"] for b in B]
R = {r["item"]: r for r in map(json.loads, open("../transcripts/library.jsonl"))}
PS = [[p["text"][:1800] for p in R[b["item"]]["passages"]] for b in B]
S = [p for x in PS for p in x]
own = np.repeat(np.arange(N), [len(x) for x in PS])
au = [set(b["authors"]) for b in B]
XP = {
    k: [x for x in map(json.loads, open("data/pairs.jsonl")) if x["kind"] == k]
    for k in ("title", "desc")
}
print("translated pairs", {k: len(v) for k, v in XP.items()}, flush=True)
GT = [json.loads(l)["text"] for l in itertools.islice(open("data/train.jsonl"), 20000)]
st = SentenceTransformer("bekko", device="cuda", model_kwargs={"dtype": torch.float32})
net = st[0].auto_model
net.load_state_dict(torch.load(START, map_location="cuda"))


def enc(T, m):
    st.max_seq_length = m
    f = st.preprocess(T) if hasattr(st, "preprocess") else st.tokenize(T)
    return F.normalize(
        st({k: v.cuda() if hasattr(v, "cuda") else v for k, v in f.items()})[
            "sentence_embedding"
        ].float(),
        dim=1,
    )


def emb(T):
    st.max_seq_length = 512
    net.eval()
    return embed_gpu(st, T, None, 48000)


def look():
    D, V = emb(X), emb(S)
    C = np.stack([V[own == i].mean(0) for i in range(N)])
    C /= np.linalg.norm(C, axis=1, keepdims=True)
    M = D @ C.T
    r = (M > M[np.arange(N), np.arange(N)][:, None]).sum(1)
    g = np.full(N, np.nan)
    g[q] = genre(D)
    s = np.full(N, np.nan)
    s[has] = series(D)[0]
    return {
        k: ci(v[held][~np.isnan(v[held])])
        for k, v in (
            ("own book", (r == 0) * 1.0),
            ("first 5", (r < 5) * 1.0),
            ("genre", g),
            ("series", s),
        )
    }


print("before", json.dumps(look()), flush=True)
G0 = torch.from_numpy(emb(GT))
r = np.random.default_rng(SEED)
torch.manual_seed(SEED)
[p.requires_grad_("tok_embeddings" not in n) for n, p in net.named_parameters()]
net.train()
opt = torch.optim.AdamW([p for p in net.parameters() if p.requires_grad], lr=1e-4)
sch = torch.optim.lr_scheduler.LinearLR(opt, 1.0, 0.05, STEPS)
for step in range(STEPS):
    j = r.choice(tr, 40, replace=False)
    m = torch.tensor([[a != b and bool(au[a] & au[b]) for b in j] for a in j], device="cuda")
    with torch.autocast("cuda", torch.bfloat16):
        U = enc([X[i] if r.random() < 0.5 else X[i].split("\n", 1)[-1] for i in j], 320)
        C = F.normalize(
            enc([PS[i][h] for i in j for h in r.choice(len(PS[i]), 3, replace=False)], 256)
            .view(40, 3, -1)
            .mean(1),
            dim=1,
        )
    L = (U @ C.T / 0.05).masked_fill(m, -1e4)
    y = torch.arange(40, device="cuda")
    ((F.cross_entropy(L, y) + F.cross_entropy(L.T, y)) / 2).backward()
    a = r.integers(0, len(GT), 48)
    with torch.autocast("cuda", torch.bfloat16):
        V = enc([GT[i] for i in a], 256)
    if WX:
        for k, n in (("title", 96), ("desc", 48)):
            b = r.choice(len(XP[k]), n, replace=False)
            y2 = torch.arange(n, device="cuda")
            with torch.autocast("cuda", torch.bfloat16):
                P, Q = enc([XP[k][i]["a"] for i in b], 192), enc([XP[k][i]["b"] for i in b], 192)
            M2 = P @ Q.T / 0.05
            (WX * (F.cross_entropy(M2, y2) + F.cross_entropy(M2.T, y2)) / 2).backward()
    (KEEP * (1 - (V * G0[a].cuda()).sum(1)).mean()).backward()
    torch.nn.utils.clip_grad_norm_(net.parameters(), 1.0)
    opt.step()
    sch.step()
    opt.zero_grad()
print("after", json.dumps(look()), flush=True)
torch.save(net.state_dict(), f"models/{TAG}.pt")
print("TUNE-DONE", TAG)
