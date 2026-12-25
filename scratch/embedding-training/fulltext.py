"""What full text adds, on Gutenberg books: fulltext.py <student weights, e.g. final-q4-300k>

Labels are Gutenberg's own shelf categories (not Open Library's), broad ones left out. A neighbour counts when it
shares a category; books by the same author never count.
 1. Teacher: Qwen3 4B reads the usual text, or the usual text and 8 passages, or the passages alone.
 2. Student: five folds by author. The student goes on training on four folds towards the teacher's similarities from
    each text, or with a passage and the description of one book as a pair, always reading the usual text itself, and
    is scored on the fifth fold's usual text. Differences are per held-out book, with a bootstrap 95% range.
Adds to fulltext.jsonl."""
import sys, hashlib, torch.nn.functional as F
from gpu import *
BROAD = {"Novels", "American Literature", "British Literature", "French Literature", "German Literature", "Russian Literature", "Literature - Other", "Classics of Literature", "Short Stories"}
B = []
for l in open("data/pg_passages.jsonl"):
    d = json.loads(l); d["cats"] = {c.split("Category:")[1].strip() for c in d["shelves"].split(";") if "Category:" in c} - BROAD
    if d["passages"] and d["cats"]: B.append(d)
def full(d, k=8): return d["text"] + "\n" + "\n".join(d["passages"][::2][:k])
T = {"description": [d["text"] for d in B], "description+passages": [full(d) for d in B], "passages": [d["title"] + "\n" + "\n".join(d["passages"][::2]) for d in B]}
C = np.array([[bool(a["cats"] & b["cats"]) for b in B] for a in B]); au = [d["authors"] for d in B]; print("books", len(B), "chance", round(float(C.mean()), 4), flush=True)
def per_book(V, idx):
    S = block_same_author(V[idx] @ V[idx].T, [au[i] for i in idx]); return np.take_along_axis(C[np.ix_(idx, idx)], np.argsort(-S, 1)[:, :10], 1).mean(1)
def rng(x):
    r = np.random.RandomState(0); m = [x[r.randint(0, len(x), len(x))].mean() for _ in range(2000)]; return [round(float(v), 4) for v in (x.mean(), *np.percentile(m, [2.5, 97.5]))]
def save(**r): open("fulltext.jsonl", "a").write(json.dumps(r) + "\n"); print(json.dumps(r), flush=True)
guard(); V = {}; todo = [k for k in T if not os.path.exists(f"vec/pg-{k}.npy") or len(np.load(f"vec/pg-{k}.npy")) != len(B)]
if todo:
    m = load_gpu("Qwen/Qwen3-Embedding-4B", "fp16", max_len=2048)
    for k in todo: t = time.time(); np.save(f"vec/pg-{k}.npy", embed_gpu(m, T[k], INSTRS["genre"], 16000)); print(k, f"{len(B) / (time.time() - t):.1f}/s", flush=True)
    del m; gc.collect(); torch.cuda.empty_cache()
every = np.arange(len(B)); V = {k: np.load(f"vec/pg-{k}.npy") for k in T}; P = {k: per_book(V[k], every) for k in T}
for k in T if len(sys.argv) < 3 else (): save(part="teacher", text=k, books=len(B), p10=rng(P[k]), minus_description=rng(P[k] - P["description"]))
# folds: works joined by a shared author stay together
par = {}
def find(a):
    while par.setdefault(a, a) != a: a = par[a]
    return a
for x in au:
    for y in x[1:]: par[find(y)] = find(x[0])
fold = np.array([int(hashlib.sha256(find(x[0]).encode()).hexdigest()[:8], 16) % 5 for x in au])
def student():
    st = SentenceTransformer(BEKKO[0], revision=BEKKO[1], device="cuda", model_kwargs={"dtype": torch.float32}); net = st[0].auto_model; net.load_state_dict(torch.load(f"models/{sys.argv[1]}.pt", map_location="cuda"))
    for q in net.embeddings.parameters(): q.requires_grad = False
    return st.tokenizer, net
def enc(tok, net, texts, n=512):
    b = tok(texts, padding=True, truncation=True, max_length=n, return_tensors="pt").to("cuda")
    with torch.autocast("cuda", torch.bfloat16): h = net(**b).last_hidden_state
    m = b["attention_mask"].unsqueeze(-1).float(); return F.normalize((h.float() * m).sum(1) / m.sum(1), dim=-1)
def kl(S, Tm):
    eye = torch.eye(len(S), dtype=torch.bool, device="cuda"); return F.kl_div(F.log_softmax((S / 0.05).masked_fill(eye, -1e4), 1), F.softmax((Tm / 0.03).masked_fill(eye, -1e4), 1), reduction="batchmean")
def embed(tok, net):
    net.eval()
    with torch.inference_mode(): return np.concatenate([enc(tok, net, T["description"][i:i + 64]).cpu().numpy() for i in range(0, len(B), 64)])
R = {}
ARMS = ("start", "description", "description+passages", "passages", "description, passage pair")
for arm in ([x for x in ARMS if x in sys.argv[2].split("|")] if len(sys.argv) > 2 else ARMS):
    out = np.zeros(len(B)); runs = 1 if arm == "start" else 3
    for f in range(5):
        for seed in range(runs):
            guard(); torch.manual_seed(seed); g = np.random.RandomState(seed); tok, net = student(); tr = np.where(fold != f)[0]; te = np.where(fold == f)[0]
            if arm != "start":
                Tm = torch.from_numpy(V[arm.split(",")[0]].astype(np.float32)).cuda(); opt = torch.optim.AdamW([q for q in net.parameters() if q.requires_grad], lr=3e-4, weight_decay=0.01); net.train()
                if "pair" in arm: net.gradient_checkpointing_enable()  # twice the texts
                for ep in range(6):
                    p = g.permutation(tr)
                    for i in range(0, len(p) - 127, 128):
                        x = p[i:i + 128]; E = enc(tok, net, [T["description"][j] for j in x], 320); loss = kl(E @ E.T, Tm[x] @ Tm[x].T)
                        if "pair" in arm:
                            L = enc(tok, net, ["\n".join(g.choice(B[j]["passages"], 2, replace=False)) for j in x], 320) @ E.T / 0.05; y = torch.arange(len(x), device="cuda"); loss = loss + 0.3 * (F.cross_entropy(L, y) + F.cross_entropy(L.T, y)) / 2
                        opt.zero_grad(); loss.backward(); torch.nn.utils.clip_grad_norm_(net.parameters(), 1.0); opt.step()
            out[te] += per_book(embed(tok, net), te) / runs; del net; torch.cuda.empty_cache()
    R[arm] = out; base = R.get("description", out); save(part="student", start=sys.argv[1], arm=arm, books=len(B), seeds=runs, p10=rng(out), minus_description=rng(out - base) if arm not in ("start", "description") else None)
print("FULLTEXT-DONE", flush=True)
