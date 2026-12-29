"""Vectors of the owner's library, made on the machine that holds the transcripts: lib_embed.py. Prints counts only.

Texts per book: the usual text (title, description), that text with 8 passages, the 8 passages, and all 16 passages
one by one (for a content vector: the mean of the normalized passage vectors)."""

import sys, glob
from gpu import *

R = [json.loads(l) for l in open("../transcripts/library.jsonl")]
R = [r for r in R if len(r["passages"]) >= 8 and r["description"]["text"]]
json.dump(
    [
        {
            "item": r["item"],
            "authors": r["authors"],
            "series": [s["name"] for s in r["series"]],
            "tags": r["tags"],
            "text": text(r["title"], r["description"]["text"]),
        }
        for r in R
    ],
    open("vec/books.json", "w"),
)
U = [text(r["title"], r["description"]["text"]) for r in R]
H = ["\n".join(p["text"][:500] for p in r["passages"][::2][:8]) for r in R]
T = {
    "description": U,
    "description+passages": [u + "\n" + h for u, h in zip(U, H)],
    "passages": [r["title"] + "\n" + h for r, h in zip(R, H)],
}
S = [(i, p["text"][:1800]) for i, r in enumerate(R) for p in r["passages"]]
np.save("vec/owner.npy", np.array([i for i, _ in S]))
print("books", len(R), "passages", len(S), flush=True)
guard()


def put(tag, kind, V):
    np.save(f"vec/{tag}-{kind}.npy", V.astype(np.float32))
    print(tag, kind, V.shape, f"{time.time() - t0:.0f}s", flush=True)


t0 = time.time()


def content(V):  # one vector a book
    o = np.load("vec/owner.npy")
    C = np.stack([V[o == i].mean(0) for i in range(len(R))])
    return C / np.linalg.norm(C, axis=1, keepdims=True)


st = SentenceTransformer("bekko", device="cuda", model_kwargs={"dtype": torch.float32})
st.max_seq_length = 512
net = st[0].auto_model
for f in ["stock"] + sorted(glob.glob("models/*.pt")):
    tag = os.path.basename(f)[:-3] if f != "stock" else f
    if f != "stock":
        net.load_state_dict(torch.load(f, map_location="cuda"))
    if os.path.exists(f"vec/{tag}-content.npy"):
        continue
    put(tag, "description", embed_gpu(st, U, None, 64000))
    put(tag, "content", content(embed_gpu(st, [t for _, t in S], None, 64000)))
del st, net
gc.collect()
torch.cuda.empty_cache()
for tag, q, budget in (("h06", "fp16", 24000), ("q4", "4bit", 9000)):
    if os.path.exists(f"vec/{tag}-passages.npy"):
        continue
    m = load_gpu(tag, q, max_len=2048)
    for k in T:
        put(tag, k, embed_gpu(m, T[k], INSTRS["genre"], budget))
    if tag == "h06":
        put(tag, "content", content(embed_gpu(m, [t for _, t in S], INSTRS["genre"], budget)))
    del m
    gc.collect()
    torch.cuda.empty_cache()
print("LIB-EMBED-DONE", flush=True)
