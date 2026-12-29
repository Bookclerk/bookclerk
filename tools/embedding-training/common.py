import json, re, html, numpy as np, torch
from sentence_transformers import SentenceTransformer
import os

BEKKO = (
    (os.environ["BEKKO_DIR"], None)
    if os.environ.get("BEKKO_DIR")
    else ("hotchpotch/bekko-embedding-v1-a8m", "c721113d59a1d91b447450324f51c4b3332c924a")
)
OL = os.path.join(os.path.dirname(os.path.abspath(__file__)), "ol_books.json")
INSTR = "Instruct: Given a book, find books that a reader of it would also enjoy\nQuery: "


def plain(d):
    d = re.sub(r"<[^>]*>", " ", d or "")
    d = html.unescape(d)
    return " ".join(d.split())


def text(title, desc, genres=None):
    parts = [title.strip()]
    if genres:
        parts.append(", ".join(genres))
    if desc:
        parts.append(plain(desc)[:1600])
    return "\n".join(parts)


def eval_books():
    o = json.load(open(OL))
    return o, [text(x["title"], x["description"]) for x in o]


def load(name, rev=None, max_len=512):
    m = SentenceTransformer(name, revision=rev, device="cpu", model_kwargs={"dtype": torch.float32})
    m.max_seq_length = max_len
    return m


def embed(m, texts, prompt=None, bs=16):
    order = np.argsort([-len(t) for t in texts])
    out = [None] * len(texts)
    with torch.inference_mode():
        for i in range(0, len(texts), bs):
            idx = order[i : i + bs]
            v = m.encode(
                [texts[j] for j in idx],
                prompt=prompt,
                batch_size=bs,
                normalize_embeddings=True,
                convert_to_numpy=True,
            )
            for j, x in zip(idx, v):
                out[j] = x
    return np.stack(out).astype(np.float32)


def score(V, o):
    V = V.astype(np.float64)
    lab = np.array([x["label"] for x in o])
    au = [set(x["authors"]) for x in o]
    S = V @ V.T
    np.fill_diagonal(S, -9)
    for i in range(len(o)):
        for j in range(len(o)):
            if i != j and au[i] & au[j]:
                S[i, j] = -9
    T = np.argsort(-S, 1)[:, :10]
    knn = float(np.mean(lab[T] == lab[:, None]))
    r = np.random.RandomState(1)
    ps = []
    for _ in range(4000):
        l = r.choice(np.unique(lab))
        s = r.choice(np.where(lab == l)[0], 5, replace=False)
        q = V[s].mean(0)
        sc = V @ q
        bad = set().union(*[au[i] for i in s])
        for i in s:
            sc[i] = -9
        t = [i for i in np.argsort(-sc) if not (au[i] & bad)][:10]
        ps.append(np.mean(lab[t] == l))
    return {"knn_p10": round(knn, 4), "seed5_p10": round(float(np.mean(ps)), 4)}
