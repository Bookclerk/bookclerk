"""Same work in English and Spanish, and the five-book test, for quick picks: match.py <model.pt>..."""
import sys
from gpu import *
st = SentenceTransformer("bekko", device="cuda", model_kwargs={"dtype": torch.float32}); st.max_seq_length = 512; o, ET = eval_books()
for m in sys.argv[1:]:
    if m != "stock": st[0].auto_model.load_state_dict(torch.load(m, map_location="cuda"))
    w = wiki_score(embed_gpu(st, wiki_texts(), None, 48000)); print(m, "five-book", score(embed_gpu(st, ET, None, 48000), o)["seed5_p10"], {k: w[k] for k in ("wiki_match_en_es", "wiki_en")}, flush=True)
