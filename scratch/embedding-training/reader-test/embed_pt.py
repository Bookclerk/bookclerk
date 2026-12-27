"""embed.py's texts with our own weights, on the card: embed_pt.py <stock or weights.pt> <out.npz>.

The same text as embed.py: title, a line break, the description without markup, cut at 1,600 characters; no instruction;
512 tokens; mean of the tokens. Run in ../embed. Public data, for measuring only: never copied into a training folder."""
import csv, html, re, sys
sys.path.insert(0, "."); from gpu import *
D = "../reader-test/data/"; f, out = sys.argv[1:3]; keys = json.load(open(D + "keys.json")); W = json.load(open(D + "works.json")); ids, T = [], []; guard()
plain = lambda d: " ".join(html.unescape(re.sub(r"<[^>]*>", " ", d or "")).split())
for b in csv.DictReader(open(D + "books.csv")):
    w = W.get(keys.get(b["book_id"], "")); d = (w or {}).get("description"); d = d.get("value") if isinstance(d, dict) else d
    if isinstance(d, str) and len(d) >= 80: ids.append(int(b["book_id"]) - 1); T.append(b["title"] + "\n" + plain(d)[:1600])
st = SentenceTransformer("bekko", device="cuda", model_kwargs={"dtype": torch.float32}); st.max_seq_length = 512
if f != "stock": st[0].auto_model.load_state_dict(torch.load(f, map_location="cuda"))
np.savez(D + out, ids=np.array(ids), V=embed_gpu(st, T, None, 24000)); print("READER-EMBED-DONE", out, len(ids))
