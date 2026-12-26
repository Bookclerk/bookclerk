"""Description and content vectors of the models in models-o/ that lack them."""
import glob, os
os.environ["CUDA_VISIBLE_DEVICES"] = ""
from gpu import *
R = [json.loads(l) for l in open("../transcripts/library.jsonl")]; B = json.load(open("vec/books.json")); by = {r["item"]: r for r in R}; R = [by[b["item"]] for b in B]; S = [p["text"][:1800] for r in R for p in r["passages"]]; o = np.load("vec/owner.npy"); assert len(o) == len(S)
st = SentenceTransformer("bekko", device="cpu", model_kwargs={"dtype": torch.float32}); st.max_seq_length = 512; net = st[0].auto_model
for f in sorted(glob.glob("models-o/*.pt")):
    t = os.path.basename(f)[:-3]
    if os.path.exists(f"vec/{t}-content.npy"): continue
    net.load_state_dict(torch.load(f, map_location="cpu")); np.save(f"vec/{t}-description.npy", embed_gpu(st, [b["text"] for b in B], None, 64000))
    V = embed_gpu(st, S, None, 64000); C = np.stack([V[o == i].mean(0) for i in range(len(B))]); np.save(f"vec/{t}-content.npy", C / np.linalg.norm(C, axis=1, keepdims=True))
