"""Own book by how a book's passages are combined: combine.py <model.pt or stock>...  On the owner's library; prints scores only.

A description searches all 545 books. mean: the mean passage vector, as every other table; best: the closest passage;
top3, top5: the mean of the closest few; mix: half mean, half top3. Held: the 109 books never trained on."""
import sys
from gpu import *
B = json.load(open("vec/books.json")); N = len(B); H = set(json.load(open("data/own-split.json"))["held"]); held = np.array([b["item"] in H for b in B]); R = {r["item"]: r for r in map(json.loads, open("../transcripts/library.jsonl"))}
P = [[p["text"][:1800] for p in R[b["item"]]["passages"]] for b in B]; own = np.repeat(np.arange(N), [len(p) for p in P]); S = [p for x in P for p in x]; rs = np.random.RandomState(0)
def ci(x): b = [x[rs.randint(0, len(x), len(x))].mean() for _ in range(2000)]; return "%.1f (%.1f to %.1f)" % tuple(100 * v for v in (x.mean(), *np.percentile(b, [2.5, 97.5])))
for m in sys.argv[1:]:
    if m in ("h06", "q4"): st = load_gpu({"h06": "microsoft/harrier-oss-v1-0.6b", "q4": "Qwen/Qwen3-Embedding-4B"}[m])
    else:
        st = SentenceTransformer("bekko", device="cuda", model_kwargs={"dtype": torch.float32}); st.max_seq_length = 512
        if m != "stock": st[0].auto_model.load_state_dict(torch.load(m, map_location="cuda"))
    D = embed_gpu(st, [b["text"] for b in B], None, 24000); V = embed_gpu(st, S, None, 24000); M = D @ V.T; C = np.stack([V[own == i].mean(0) for i in range(N)]); C /= np.linalg.norm(C, axis=1, keepdims=True); T = [np.sort(M[:, own == i], 1)[:, ::-1] for i in range(N)]
    F = {"mean": D @ C.T, "best": np.stack([t[:, 0] for t in T], 1), "top3": np.stack([t[:, :3].mean(1) for t in T], 1), "top5": np.stack([t[:, :5].mean(1) for t in T], 1)}; F["mix"] = (F["mean"] + F["top3"]) / 2
    for k, s in F.items(): r = (s > s[np.arange(N), np.arange(N)][:, None]).sum(1); print(os.path.basename(m), k, "| held first", ci((r[held] == 0) * 1.), "first 5", ci((r[held] < 5) * 1.), "|", "all 545 first" if m in ("stock", "h06", "q4") or "own" not in m and "cand" not in m else "(all, trained on) first", ci((r == 0) * 1.), "first 5", ci((r < 5) * 1.), flush=True)
    del st; gc.collect(); torch.cuda.empty_cache()
