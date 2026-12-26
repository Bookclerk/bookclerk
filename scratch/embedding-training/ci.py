"""95% intervals of every measure, on the processor: ci.py <model.pt or stock>... ; the last one is also compared with each other one, book by book.

Books (or pairs) are drawn again 3,000 times. The five-book measure draws five books of a genre, so its interval comes
from how much each single book moves it."""
import os, sys
os.environ["CUDA_VISIBLE_DEVICES"] = ""; M = sys.argv[1:]
import json, numpy as np, torch
from gpu import *
from common import *
st = SentenceTransformer("bekko", device="cpu", model_kwargs={"dtype": torch.float32}); st.max_seq_length = 512; net = st[0].auto_model; base = {k: v.clone() for k, v in net.state_dict().items()}
rd = lambda f: [json.loads(l) for l in open(f)]
X, Z, Y2 = rd("data/pairs-dev.jsonl"), rd("data/series-dev.jsonl"), list({x["work"]: x for x in rd("data/second-dev.jsonl")}.values()); ml = json.load(open("works_ml.json")); o, ET = eval_books()
def hit10(S, lab, labc=None): return ((lab if labc is None else labc)[np.argsort(-S, 1)[:, :10]] == lab[:, None]).mean(1)
def five(V, n=20000):
    lab = np.array([x["label"] for x in o]); au = [set(x["authors"]) for x in o]; r = np.random.RandomState(1); U = np.unique(lab); A = np.array([[bool(a & b) for b in au] for a in au]); s1 = np.zeros(len(o)); s0 = np.zeros(len(o))
    for _ in range(n):
        l = r.choice(U); s = r.choice(np.where(lab == l)[0], 5, replace=False); sc = V @ V[s].mean(0); sc[s] = -9; sc[A[s].any(0)] = -9; v = np.mean(lab[np.argsort(-sc)[:10]] == l); s1[s] += v; s0[s] += 1
    return s1 / np.maximum(s0, 1), lab
def one(m):
    net.load_state_dict(base if m == "stock" else torch.load(m, map_location="cpu")); E = lambda T: np.asarray(embed_gpu(st, list(T), None, 64000), np.float32); H = {}
    V = E(z["text"] for z in Z); S = V @ V.T; np.fill_diagonal(S, -9); H["series, Wikidata"] = np.array([bool(set(Z[i]["series"]) & set(Z[j]["series"])) for i, j in enumerate(S.argmax(1))], float)
    near = lambda a, b: (np.argmax(E(a) @ E(b).T, 1) == np.arange(len(a))).astype(float)
    H["other description"] = near([x["a"].split("\n", 1)[-1] for x in Y2], [x["b"] for x in Y2])
    q = [x for x in X if x["kind"] == "desc"][:700]; H["description, other language"] = near([x["a"] for x in q], [x["b"] for x in q])
    V = E(x["text"] for x in DEV); H["dev genre"] = hit10(block_same_author(V @ V.T, [x["authors"] for x in DEV]), np.array([x["label"] for x in DEV]))
    V = E(ET); H["test, one book"] = hit10(block_same_author(V @ V.T, [x["authors"] for x in o]), np.array([x["label"] for x in o])); F, lab = five(V)
    L = E(x["title"] + "\n" + ", ".join(x["authors"]) for x in o); H["listing finds book"] = (np.argmax(L @ V.T, 1) == np.arange(len(o))).astype(float)
    for l in ("de", "es", "fr"): W = [w["titles"] for w in ml if "en" in w["titles"] and l in w["titles"] and w["titles"]["en"].lower() != w["titles"][l].lower()]; H["title en-" + l] = near([w["en"] for w in W], [w[l] for w in W])
    V = E(wiki_texts()); lb = np.array([WIKI[i]["label"] for i, _, _ in WT]); lg = np.array([l for _, l, _ in WT]); wk = np.array([i for i, _, _ in WT]); S = V @ V.T; S2 = block_same_author(S.copy(), [[f"w{i}"] + WIKI[i].get("authors", []) for i, _, _ in WT])
    for l in ("en", "es", "fr", "de"): k = lg == l; H["Wikipedia genre " + l] = hit10(S2[np.ix_(k, k)], lb[k])
    e = lg == "en"
    for l in ("de", "es"): k = lg == l; H["Wikipedia genre en-" + l] = hit10(S2[np.ix_(e, k)], lb[e], lb[k])
    k = lg == "es"; b = np.isin(wk, wk[k]) & e; H["same work en-es"] = (wk[k][np.argmax(S[np.ix_(b, k)], 1)] == wk[b]).astype(float); return H, F, lab
R = {m: one(m) for m in M}; r = np.random.RandomState(0)
def ci(d): n = len(d); m = np.array([d[r.randint(0, n, n)].mean() for _ in range(3000)]); return [round(100 * float(v), 1) for v in (d.mean(), *np.percentile(m, [2.5, 97.5]))]
def ci5(f, lab): U = np.unique(lab); m = np.mean([f[lab == l].mean() for l in U]); se = 5 * np.sqrt(sum(f[lab == l].var(ddof=1) / (lab == l).sum() for l in U)) / len(U); return [round(100 * float(v), 1) for v in (m, m - 1.96 * se, m + 1.96 * se)]
last = M[-1]
for k in ["test, five-book"] + list(R[last][0]):
    g = (lambda m: ci5(R[m][1], R[m][2])) if k == "test, five-book" else (lambda m: ci(R[m][0][k])); d = (lambda m: ci5(R[last][1] - R[m][1], R[m][2])) if k == "test, five-book" else (lambda m: ci(R[last][0][k] - R[m][0][k]))
    print(k, "|", " | ".join("%s (%s to %s)" % tuple(g(m)) for m in M), "| last minus:", " | ".join("%s (%s to %s)" % tuple(d(m)) for m in M[:-1]), flush=True)
print("CI-DONE")
