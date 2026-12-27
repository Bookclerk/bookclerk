"""Vectors of the owner's library from one student: lib_student.py <weights.pt> <tag>. Astraeus only; prints counts."""
import sys
from gpu import *
f, tag = sys.argv[1:3]; R = {r["item"]: r for r in map(json.loads, open("../transcripts/library.jsonl"))}; B = json.load(open("vec/books.json")); guard()
st = SentenceTransformer("bekko", device="cuda", model_kwargs={"dtype": torch.float32}); st.max_seq_length = 512; st[0].auto_model.load_state_dict(torch.load(f, map_location="cuda"))
P = [[p["text"][:1800] for p in R[b["item"]]["passages"]] for b in B]; at = np.concatenate([[0], np.cumsum([len(p) for p in P])]); V = embed_gpu(st, [t for p in P for t in p], None, 24000)
C = np.stack([V[a:z].mean(0) for a, z in zip(at, at[1:])]); np.save(f"vec/{tag}-content.npy", (C / np.linalg.norm(C, axis=1, keepdims=True)).astype(np.float32)); np.save(f"vec/{tag}-description.npy", embed_gpu(st, [b["text"] for b in B], None, 24000).astype(np.float32)); print("LIBS-DONE", tag, len(B))
