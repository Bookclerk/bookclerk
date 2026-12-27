"""Bodies of the library's descriptions, English and German, and the content vectors: lib_body.py <stock or weights.pt> <tag>. Astraeus only."""
import sys
from gpu import *
f, tag = sys.argv[1:3]; R = {r["item"]: r for r in map(json.loads, open("../transcripts/library.jsonl"))}; B = json.load(open("vec/books.json")); G = {d["item"]: d["text"] for d in map(json.loads, open("own/german.jsonl"))}; guard()
st = SentenceTransformer("bekko", device="cuda", model_kwargs={"dtype": torch.float32}); st.max_seq_length = 512
if f != "stock": st[0].auto_model.load_state_dict(torch.load(f, map_location="cuda"))
P = [[p["text"][:1800] for p in R[b["item"]]["passages"]] for b in B]; at = np.concatenate([[0], np.cumsum([len(p) for p in P])]); E = lambda t: embed_gpu(st, t, None, 24000).astype(np.float32); V = E([t for p in P for t in p]); C = np.stack([V[a:z].mean(0) for a, z in zip(at, at[1:])])
np.savez(f"vec/body-{tag}.npz", content=C / np.linalg.norm(C, axis=1, keepdims=True), en=E([b["text"].split("\n", 1)[-1] for b in B]), de=E([G.get(b["item"], "") or "-" for b in B])); print("BODY-DONE", tag, len(G))
